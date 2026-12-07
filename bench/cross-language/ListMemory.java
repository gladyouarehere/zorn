// Measure shallow sizes of the upstream List's live nodes using the JDK agent API.
import java.lang.instrument.Instrumentation;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.IdentityHashMap;

public final class ListMemory {
    private static Instrumentation instrumentation;

    public static void premain(String arguments, Instrumentation inst) { instrumentation = inst; }

    public static void main(String[] args) throws Exception {
        Class<?> listType = Class.forName("List");
        Object list = listType.getConstructor().newInstance();
        Class<?> nodeType = listType.getDeclaredClasses()[0];
        Method make = listType.getDeclaredMethod("makeList", int.class);
        Method tail = listType.getDeclaredMethod("tail", nodeType, nodeType, nodeType);
        Field next = nodeType.getDeclaredField("next");
        make.setAccessible(true);
        tail.setAccessible(true);
        next.setAccessible(true);
        Object x = make.invoke(list, 15), y = make.invoke(list, 10), z = make.invoke(list, 6);
        IdentityHashMap<Object, Boolean> seen = new IdentityHashMap<>();
        long bytes = 0;
        for (Object root : new Object[] {x, y, z}) {
            for (Object node = root; node != null; node = next.get(node)) {
                if (seen.put(node, Boolean.TRUE) != null) throw new IllegalStateException("repeated node");
                bytes += instrumentation.getObjectSize(node);
            }
        }
        int result = 0;
        for (Object node = tail.invoke(list, x, y, z); node != null; node = next.get(node)) result++;
        if (result != 10 || seen.size() != 31) throw new IllegalStateException("List oracle mismatch");
        System.out.println("{\"result\":" + result + ",\"peak_heap_bytes\":" + bytes +
                           ",\"live_nodes\":" + seen.size() + "}");
    }
}
