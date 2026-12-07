import io.netty.bootstrap.ServerBootstrap;
import io.netty.buffer.Unpooled;
import io.netty.channel.ChannelFutureListener;
import io.netty.channel.ChannelHandlerContext;
import io.netty.channel.ChannelInitializer;
import io.netty.channel.SimpleChannelInboundHandler;
import io.netty.channel.nio.NioEventLoopGroup;
import io.netty.channel.socket.SocketChannel;
import io.netty.channel.socket.nio.NioServerSocketChannel;
import io.netty.handler.codec.http.DefaultFullHttpResponse;
import io.netty.handler.codec.http.FullHttpRequest;
import io.netty.handler.codec.http.HttpHeaderNames;
import io.netty.handler.codec.http.HttpHeaderValues;
import io.netty.handler.codec.http.HttpObjectAggregator;
import io.netty.handler.codec.http.HttpResponseStatus;
import io.netty.handler.codec.http.HttpServerCodec;
import io.netty.handler.codec.http.HttpUtil;
import io.netty.handler.codec.http.HttpVersion;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicLong;

public final class NettyServer {
    public static void main(String[] args) throws Exception {
        int size = Integer.parseInt(args[0]);
        int workers = Integer.parseInt(args[1]);
        byte[] body = size == 3 ? "ok\n".getBytes(StandardCharsets.US_ASCII) : new byte[size];
        if (size != 3) Arrays.fill(body, (byte) 'x');
        AtomicLong count = new AtomicLong();
        NioEventLoopGroup boss = new NioEventLoopGroup(1);
        NioEventLoopGroup group = new NioEventLoopGroup(workers);
        try {
            var server = new ServerBootstrap().group(boss, group).channel(NioServerSocketChannel.class)
                .childHandler(new ChannelInitializer<SocketChannel>() {
                    @Override protected void initChannel(SocketChannel channel) {
                        channel.pipeline().addLast(new HttpServerCodec(4096, 8192, 8192));
                        channel.pipeline().addLast(new HttpObjectAggregator(0));
                        channel.pipeline().addLast(new SimpleChannelInboundHandler<FullHttpRequest>() {
                            @Override protected void channelRead0(ChannelHandlerContext ctx, FullHttpRequest req) {
                                if (!req.decoderResult().isSuccess()) { reject(ctx); return; }
                                count.incrementAndGet();
                                boolean keep = HttpUtil.isKeepAlive(req);
                                var response = new DefaultFullHttpResponse(HttpVersion.HTTP_1_1,
                                    HttpResponseStatus.OK, Unpooled.wrappedBuffer(body));
                                response.headers().setInt(HttpHeaderNames.CONTENT_LENGTH, body.length);
                                if (!keep) response.headers().set(HttpHeaderNames.CONNECTION, HttpHeaderValues.CLOSE);
                                var sent = ctx.writeAndFlush(response);
                                if (!keep) sent.addListener(ChannelFutureListener.CLOSE);
                            }
                            @Override public void exceptionCaught(ChannelHandlerContext ctx, Throwable error) {
                                reject(ctx);
                            }
                            private void reject(ChannelHandlerContext ctx) {
                                var response = new DefaultFullHttpResponse(HttpVersion.HTTP_1_1,
                                    HttpResponseStatus.BAD_REQUEST, Unpooled.EMPTY_BUFFER);
                                response.headers().setInt(HttpHeaderNames.CONTENT_LENGTH, 0);
                                response.headers().set(HttpHeaderNames.CONNECTION, HttpHeaderValues.CLOSE);
                                ctx.writeAndFlush(response).addListener(ChannelFutureListener.CLOSE);
                            }
                        });
                    }
                }).bind("127.0.0.1", 0).sync().channel();
            System.out.println("PORT " + ((InetSocketAddress) server.localAddress()).getPort());
            try (var input = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.US_ASCII))) {
                String line;
                while ((line = input.readLine()) != null) {
                    if (line.equals("stats")) System.out.println("COUNT " + count.get());
                    else if (line.equals("stop")) break;
                }
            }
            server.close().sync();
        } finally {
            boss.shutdownGracefully(0, 0, java.util.concurrent.TimeUnit.SECONDS).sync();
            group.shutdownGracefully(0, 0, java.util.concurrent.TimeUnit.SECONDS).sync();
        }
    }
}
