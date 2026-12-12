// Checks: a full squeeze starts a vibration until stopped (0.3, 80 Hz);
// letting go makes the app stop it (xrStopHapticFeedback): amplitude 0, one stop.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("left", #{squeeze: 1.0});
frames(2);
let h = haptics("left");
expect(h.count == 1 && near(h.amplitude, 0.3, 0.001), "vibrating at 0.3: " + h);
expect(h.last.duration_ns == (), "until stopped (no duration): " + h.last);
frames(30);
expect(near(haptics("left").amplitude, 0.3, 0.001), "still vibrating 30 frames later");
release("left");
frames(2);
h = haptics("left");
expect(h.stops == 1, "stopped once: " + h.stops);
expect(h.amplitude == 0.0, "amplitude 0");
expect(h.history[h.history.len() - 1].stop == true, "the history ends with the stop: " + h.history);
