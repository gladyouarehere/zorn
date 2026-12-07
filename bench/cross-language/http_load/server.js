'use strict';
const cluster = require('node:cluster');
const http = require('node:http');
const readline = require('node:readline');
const size = Number(process.argv[2]);
const workers = Number(process.argv[3]);
const body = size === 3 ? Buffer.from('ok\n') : Buffer.alloc(size, 120);

function serve(report) {
  let count = 0;
  const server = http.createServer({maxHeaderSize: 8192}, (req, res) => {
    count++;
    res.writeHead(200, {'Content-Length': body.length});
    res.end(body);
  });
  server.on('clientError', (err, socket) => {
    const code = err.code === 'HPE_HEADER_OVERFLOW' ? 431 : 400;
    socket.end(`HTTP/1.1 ${code} Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`);
  });
  server.listen(0, '127.0.0.1', () => report(server.address().port));
  return () => count;
}
if (workers > 1 && cluster.isPrimary) {
  let ready = 0, port;
  const children = Array.from({length: workers}, () => cluster.fork());
  let snapshot = null;
  for (const child of children) child.on('message', msg => {
    if (msg.port) {
      if (port !== undefined && port !== msg.port) throw Error('worker ports differ');
      port = msg.port;
      if (++ready === workers) console.log(`PORT ${port}`);
    } else if (msg.count !== undefined && snapshot) {
      snapshot.total += msg.count;
      if (++snapshot.replies === workers) { console.log(`COUNT ${snapshot.total}`); snapshot = null; }
    }
  });
  readline.createInterface({input: process.stdin}).on('line', line => {
    if (line === 'stats') {
      if (snapshot) throw Error('overlapping stats');
      snapshot = {total: 0, replies: 0};
      children.forEach(child => child.send('stats'));
    } else if (line === 'stop') {
      cluster.disconnect(() => process.exit(0));
    }
  });
} else if (cluster.isWorker) {
  const count = serve(port => process.send({port}));
  process.on('message', msg => { if (msg === 'stats') process.send({count: count()}); });
} else {
  const count = serve(port => console.log(`PORT ${port}`));
  readline.createInterface({input: process.stdin}).on('line', line => {
    if (line === 'stats') console.log(`COUNT ${count()}`);
    else if (line === 'stop') process.exit(0);
  });
}
