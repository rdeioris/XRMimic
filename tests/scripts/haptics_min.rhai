// Checks: B sends the shortest pulse (XR_MIN_HAPTIC_DURATION, amplitude 1,
// unspecified frequency): the runtime's minimum duration and frequency.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("right", #{b: true});
frames(2);
let h = haptics("right");
expect(h.count == 1, "one pulse");
expect(h.last.amplitude == 1.0, "amplitude 1: " + h.last);
log("the shortest pulse: " + h.last);
expect(h.last.duration_ns > 0 && h.last.duration_ns <= 20000000, "a short pulse: " + h.last.duration_ns + " ns");
expect(h.last.frequency >= 0.0, "a frequency");
