// Checks: the same script on the same app gives the same frames: the runner
// runs it twice and compares the two eye captures byte for byte.
// app: probe
// repeat: 2
// identical: end.png
import "lib/probe" as probe;
probe::start();
controller("right", #{trigger: 0.7});
turn(#{yaw: 0.2, pitch: -0.1}, 9);
walk([0.1, 0.0, -0.2], 5);
controller("left", #{thumbstick: [-0.3, 0.6], squeeze: 1.0});
frames(4);
put("left", #{position: [0.1, 1.4, -0.6]});
frames(3);
capture("end.png");
expect(frame() > 20, "frames: " + frame());
