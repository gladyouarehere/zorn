import com.sun.net.httpserver.HttpServer;
import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicLong;

public final class JdkServer {
    public static void main(String[] args) throws Exception {
        int size = Integer.parseInt(args[0]);
        int workers = Integer.parseInt(args[1]);
        byte[] body = size == 3 ? "ok\n".getBytes(StandardCharsets.US_ASCII) : new byte[size];
        if (size != 3) Arrays.fill(body, (byte) 'x');
        AtomicLong count = new AtomicLong();
        HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 256);
        ExecutorService executor = Executors.newFixedThreadPool(workers);
        server.setExecutor(executor);
        server.createContext("/", exchange -> {
            count.incrementAndGet();
            if ("close".equalsIgnoreCase(exchange.getRequestHeaders().getFirst("Connection"))) {
                exchange.getResponseHeaders().set("Connection", "close");
            }
            exchange.sendResponseHeaders(200, body.length);
            try (var out = exchange.getResponseBody()) { out.write(body); }
        });
        server.start();
        System.out.println("PORT " + server.getAddress().getPort());
        try (var input = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.US_ASCII))) {
            String line;
            while ((line = input.readLine()) != null) {
                if (line.equals("stats")) System.out.println("COUNT " + count.get());
                else if (line.equals("stop")) break;
            }
        } finally {
            server.stop(0);
            executor.shutdownNow();
        }
    }
}
