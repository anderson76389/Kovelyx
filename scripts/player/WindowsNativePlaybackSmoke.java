import java.awt.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import javax.imageio.ImageIO;
import javax.swing.SwingUtilities;
import com.sun.net.httpserver.HttpServer;
import java.net.InetSocketAddress;
import java.net.URI;
import java.util.concurrent.atomic.AtomicInteger;

/** Exercises the bridge and DLLs from the shipped application, without provider credentials. */
public final class WindowsNativePlaybackSmoke {
    private static long cpuMillis() {
        return ProcessHandle.current().info().totalCpuDuration().map(java.time.Duration::toMillis).orElse(-1L);
    }

    public static void main(String[] args) throws Exception {
        Frame frame = new Frame("Kovelyx native playback verification");
        Canvas canvas = new Canvas();
        SwingUtilities.invokeAndWait(() -> {
            frame.add(canvas);
            frame.setSize(640, 400);
            frame.setVisible(true);
        });
        Object bridge = null;
        Class<?> type = null;
        long handle = 0;
        HttpServer server = null;
        try {
            Field peerField = Component.class.getDeclaredField("peer");
            peerField.setAccessible(true);
            Object peer = peerField.get(canvas);
            Method hwndMethod = null;
            for (Class<?> c = peer.getClass(); c != null && hwndMethod == null; c = c.getSuperclass()) {
                try { hwndMethod = c.getDeclaredMethod("getHWnd"); } catch (NoSuchMethodException ignored) {}
            }
            if (hwndMethod == null) throw new AssertionError("Windows HWND unavailable");
            hwndMethod.setAccessible(true);
            long hwnd = ((Number) hwndMethod.invoke(peer)).longValue();
            type = Class.forName("com.kovelyx.app.features.player.desktop.NativePlayerBridge");
            bridge = type.getField("INSTANCE").get(null);
            Class<?> sinkType = Class.forName("com.kovelyx.app.features.player.desktop.NativePlayerEventSink");
            AtomicInteger rtxStatus = new AtomicInteger(-1);
            Object sink = Proxy.newProxyInstance(sinkType.getClassLoader(), new Class<?>[]{sinkType},
                (proxy, method, values) -> {
                    if (method.getName().equals("onPlayerEvent") && values != null && "rtxStatus".equals(values[0]))
                        rtxStatus.set(((Number)values[1]).intValue());
                    return null;
                });
            String controls = (String) type.getMethod("getControlsPageUrl").invoke(bridge);
            System.out.println("Native library and control assets loaded");
            handle = ((Number) type.getMethod("create", long.class, String.class, String[].class,
                boolean.class, long.class, String.class, int.class, boolean.class, sinkType)
                .invoke(bridge, hwnd, args[0], new String[0], true, 0L, controls, 1, false, sink)).longValue();
            if (handle == 0) throw new AssertionError("No native player handle");
            long deadline = System.nanoTime() + 30_000_000_000L;
            long position = 0;
            long duration = 0;
            while (System.nanoTime() < deadline) {
                position = ((Number) type.getMethod("positionMs", long.class).invoke(bridge, handle)).longValue();
                duration = ((Number) type.getMethod("durationMs", long.class).invoke(bridge, handle)).longValue();
                if (position >= 800 && duration >= 1800) break;
                Thread.sleep(100);
            }
            if (position < 800 || duration < 1800) {
                throw new AssertionError("Video never progressed: position=" + position + ", duration=" + duration);
            }
            Method updateControls = type.getMethod("updateControls", long.class, String.class);
            Method positionMs = type.getMethod("positionMs", long.class);
            Method playbackStats = type.getMethod("windowsPlaybackStats", long.class);
            long cpuStart = cpuMillis();
            long wallStart = System.nanoTime();
            for (boolean visible : new boolean[]{true, false}) {
                updateControls.invoke(bridge, handle, "{\"controlsVisible\":" + visible + "}");
                long start = ((Number) positionMs.invoke(bridge, handle)).longValue();
                long previous = start;
                long lastAdvance = System.nanoTime();
                long phaseDeadline = lastAdvance + 8_000_000_000L;
                while (previous - start < 2500 && System.nanoTime() < phaseDeadline) {
                    Thread.sleep(100);
                    long current = ((Number) positionMs.invoke(bridge, handle)).longValue();
                    long now = System.nanoTime();
                    if (current > previous) {
                        lastAdvance = now;
                    } else if (now - lastAdvance > 2_500_000_000L) {
                        throw new AssertionError("1080p playback stalled at " + current + "/" + duration +
                            " ms, controlsVisible=" + visible);
                    }
                    previous = current;
                }
                if (previous - start < 2500) throw new AssertionError("Insufficient 1080p progression");
                System.out.println("1080p: controlsVisible=" + visible + ", advanced " + (previous - start) + " ms");
            }
            // Comparable between two builds on the same runner; not a physical-device benchmark.
            System.out.println("PLAYER_COST cpuMs=" + (cpuMillis() - cpuStart) + " wallMs="
                + (System.nanoTime() - wallStart) / 1_000_000L + " stats=" + playbackStats.invoke(bridge, handle));
            ImageIO.write(new Robot().createScreenCapture(frame.getBounds()), "png", new File(args[1]));
            System.out.println("PASS: native MP4 playback, position=" + position + ", duration=" + duration);
            type.getMethod("dispose", long.class).invoke(bridge, handle);
            handle = 0;

            // Online sources also require forwarding provider headers and resuming
            // a loadfile request. Use only a private loopback fixture, never real tokens.
            byte[] video = Files.readAllBytes(Path.of(URI.create(args[0])));
            AtomicInteger served = new AtomicInteger();
            server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
            server.createContext("/video.mp4", exchange -> {
                try {
                    if (!"ok".equals(exchange.getRequestHeaders().getFirst("X-Kovelyx-Smoke"))) {
                        exchange.sendResponseHeaders(403, -1);
                        return;
                    }
                    int start = 0;
                    int end = video.length - 1;
                    int status = 200;
                    String range = exchange.getRequestHeaders().getFirst("Range");
                    if (range != null && range.matches("bytes=\\d+-\\d*")) {
                        String[] pieces = range.substring(6).split("-", -1);
                        start = Integer.parseInt(pieces[0]);
                        if (!pieces[1].isEmpty()) end = Math.min(end, Integer.parseInt(pieces[1]));
                        if (start > end) {
                            exchange.sendResponseHeaders(416, -1);
                            return;
                        }
                        status = 206;
                        exchange.getResponseHeaders().set("Content-Range", "bytes " + start + "-" + end + "/" + video.length);
                    }
                    exchange.getResponseHeaders().set("Content-Type", "video/mp4");
                    exchange.getResponseHeaders().set("Accept-Ranges", "bytes");
                    exchange.sendResponseHeaders(status, end - start + 1);
                    exchange.getResponseBody().write(video, start, end - start + 1);
                    served.incrementAndGet();
                } finally { exchange.close(); }
            });
            server.start();
            String url = "http://127.0.0.1:" + server.getAddress().getPort() + "/video.mp4";
            handle = ((Number) type.getMethod("create", long.class, String.class, String[].class,
                boolean.class, long.class, String.class, int.class, boolean.class, sinkType)
                .invoke(bridge, hwnd, url, new String[]{"X-Kovelyx-Smoke: ok"}, true, 500L, controls, 1, true, sink)).longValue();
            deadline = System.nanoTime() + 30_000_000_000L;
            position = 0;
            duration = 0;
            while (System.nanoTime() < deadline) {
                position = ((Number) type.getMethod("positionMs", long.class).invoke(bridge, handle)).longValue();
                duration = ((Number) type.getMethod("durationMs", long.class).invoke(bridge, handle)).longValue();
                if (position >= 1000 && duration >= 1800) break;
                Thread.sleep(100);
            }
            if (served.get() == 0 || position < 1000 || duration < 1800) {
                throw new AssertionError("HTTP video/headers/resume failed: requests=" + served.get() + ", position=" + position + ", duration=" + duration);
            }
            if (rtxStatus.get() < 0) throw new AssertionError("RTX request never reported its runtime status");
            System.out.println("RTX requested: status=" + rtxStatus.get() + " (0=standard fallback, 1=pipeline configured, 2=upscale unnecessary)");
            System.out.println("PASS: HTTP MP4, provider header, resume and second player creation, position=" + position);
            if (args.length == 3) {
                type.getMethod("dispose", long.class).invoke(bridge, handle);
                handle = 0;
                Method stats = type.getMethod("windowsPlaybackStats", long.class);
                Path report = Path.of(args[1]).resolveSibling("episode-1080p.jsonl");
                try (BufferedWriter log = Files.newBufferedWriter(report)) {
                    for (int episode = 1; episode <= 3; episode++) {
                        handle = ((Number) type.getMethod("create", long.class, String.class, String[].class,
                            boolean.class, long.class, String.class, int.class, boolean.class, sinkType)
                            .invoke(bridge, hwnd, args[2], new String[0], true, 0L, controls, 1, false, sink)).longValue();
                        long target = episode == 1 ? 22 * 60_000L - 1000 : 30_000L;
                        long lastPosition = 0;
                        long lastAdvance = System.nanoTime();
                        long started = lastAdvance;
                        while (lastPosition < target) {
                            Thread.sleep(2000);
                            long now = System.nanoTime();
                            long current = ((Number) positionMs.invoke(bridge, handle)).longValue();
                            if (current > lastPosition) lastAdvance = now;
                            if (now - lastAdvance > 20_000_000_000L || now - started > (target + 90_000L) * 1_000_000L)
                                throw new AssertionError("Episode " + episode + " stalled at " + current);
                            lastPosition = current;
                            log.write("{\"episode\":" + episode + ",\"positionMs\":" + current
                                + ",\"stats\":" + stats.invoke(bridge, handle) + "}");
                            log.newLine();
                            log.flush();
                        }
                        System.out.println("Episode " + episode + " before close: " + stats.invoke(bridge, handle));
                        type.getMethod("dispose", long.class).invoke(bridge, handle);
                        handle = 0;
                        Thread.sleep(1500);
                        String afterClose = (String) stats.invoke(bridge, 0L);
                        log.write("{\"episode\":" + episode + ",\"afterClose\":" + afterClose + "}");
                        log.newLine();
                        System.out.println("Episode " + episode + " closed: " + afterClose);
                    }
                }
            }
        } catch (InvocationTargetException failure) {
            throw new RuntimeException("Packaged native player failed", failure.getCause());
        } finally {
            if (handle != 0) type.getMethod("dispose", long.class).invoke(bridge, handle);
            if (server != null) server.stop(0);
            SwingUtilities.invokeAndWait(frame::dispose);
        }
    }
}
