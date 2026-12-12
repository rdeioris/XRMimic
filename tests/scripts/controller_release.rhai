// Checks: what controller() sets is held frame after frame until release()
// (or another controller() changes it); release() lets go of everything.
// app: probe
import "lib/probe" as probe;
probe::start();
controller("right", #{trigger: 0.8, a: true, thumbstick: [1.0, 0.0]});
frames(30);
expect(probe::reads("right", "trigger", [200, 250, 0]), "still held after 30 frames: " + probe::cell("right", "trigger"));
controller("right", #{a: false});
frames(2);
expect(probe::reads("right", "buttons", [0, 0, 0]), "A let go");
expect(probe::cell("right", "trigger")[0] == 200, "the trigger still held");
release("right");
frames(2);
expect(probe::reads("right", "trigger", [0, 0, 0]), "released: trigger");
expect(probe::reads("right", "stick", [125, 125, 0]), "released: stick");
