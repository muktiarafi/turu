import com.muktiarafi.turu.SlotHandoverLatch;
import java.util.Set;

/** Baseline observations from f849008e9. See ANDROID_RELIABILITY_HANDOVER.md before running. */
public class LifecycleAudit {
    private static void check(boolean condition, String observation) {
        if (!condition) {
            throw new AssertionError("Behavior changed. Recheck " + observation);
        }
        System.out.println(observation);
    }

    public static void main(String[] args) {
        var latch = new SlotHandoverLatch();
        latch.onSurfaceCreated();
        latch.startHanding(42, 1);
        latch.onSurfaceDestroyed();
        latch.onSurfaceCreated();
        check(!latch.clearStaleHanding(Set.of(1, 2)) && latch.getHandingToken() == 42,
                "A missing detach reply still blocks handover after surface recreation");
        check(latch.clearStaleHanding(Set.of(2)) && latch.getHandingToken() == 0,
                "Control with a disconnected slot clears the token");
    }
}
