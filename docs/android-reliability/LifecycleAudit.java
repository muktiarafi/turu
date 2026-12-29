import com.muktiarafi.turu.SlotHandoverLatch;
import com.muktiarafi.turu.SlotRecovery;
import com.muktiarafi.turu.SlotShellKt;
import java.util.List;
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
        var state = new SlotRecovery();
        state.onStartSlot(1, 0L);
        check(state.initialWatchdogDelay(1, true, 0L) == 6_000L,
                "A fresh bind has a six-second watchdog");
        state.onConnected(1);
        check(state.initialWatchdogDelay(1, true, 90_000L) == null
                        && state.watchdogDelayAfterAttempt(1, true) == null,
                "A bound slot with no ready hello has no watchdog at 90 seconds");
        check(!state.onTabSelected(1, true, 90_000L),
                "Reselecting the bound slot schedules no rebind");
        var plan = state.onForeground(1, 90_000L);
        check(plan.getRecoverNow().isEmpty() && plan.getWatchdogs().isEmpty(),
                "Returning to the foreground gives " + plan);
        check(SlotShellKt.shouldShowOverlay(true, 1, 1, Set.of()),
                "The starting overlay stays visible without a ready hello");

        var noBinder = new SlotRecovery();
        noBinder.onStartSlot(1, 0L);
        check(noBinder.onForeground(1, 90_000L).getRecoverNow().equals(List.of(1)),
                "Control with no binder schedules recovery");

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
