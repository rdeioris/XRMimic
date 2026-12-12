// Checks: a trigger pull makes the app send a pulse (0.8, 160 Hz, 100 ms):
// haptics() counts it with its amplitude, frequency and duration.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(haptics("right").count == 0, "no pulse yet");
controller("right", #{trigger: 1.0});
frames(2);
let h = haptics("right");
expect(h.count == 1, "one pulse: " + h.count);
expect(near(h.last.amplitude, 0.8, 0.001) && h.last.frequency == 160.0, "0.8 at 160 Hz: " + h.last);
expect(h.last.duration_ns == 100000000, "100 ms: " + h.last.duration_ns);
expect(haptics("left").count == 0, "nothing on the left");
release("right");
frames(2);
controller("right", #{trigger: 1.0});
frames(2);
expect(haptics("right").count == 2, "a second pull, a second pulse");
expect(probe::cell("right", "menu")[2] == 50, "the app counted two pulses: " + probe::cell("right", "menu"));
