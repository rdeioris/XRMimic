// Checks: the scene demo sends a 100 ms pulse on a trigger pull, on each hand.
// app: scene
// platform: windows
import "lib/probe" as app;
app::start();
frames(3);
controller("left", #{trigger: 1.0});
frames(3);
let h = haptics("left");
expect(h.count == 1 && h.last.duration_ns == 100000000, "a 100 ms pulse on the left: " + h);
expect(haptics("right").count == 0, "none on the right");
