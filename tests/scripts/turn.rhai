// Checks: turn() turns the user over exact frames; held controllers turn
// with the user (their markers stay), one put down moves across the picture.
// app: probe
import "lib/probe" as probe;
probe::start();
let held = probe::find("right", probe::marker("right"));
put("left", #{position: [0.0, 1.3, -0.6]});
frames(1);
let before = probe::find("right", probe::marker("left"));
require(held != () && before != (), "both markers in the right eye");
let f0 = frame();
turn(#{yaw: 0.3}, 10);
expect(frame() == f0 + 10, "ten frames: " + (frame() - f0));
expect(near(state().session.user.yaw, 0.3, 0.0001), "yaw 0.3: " + state().session.user.yaw);
expect(probe::find("right", probe::marker("right")) == held, "the held controller turned with the user");
let after = probe::find("right", probe::marker("left"));
// Turning left (positive yaw) moves what is ahead to the right.
expect(after != () && after[0] > before[0] + 20, "the put-down controller moved right: " + before + " -> " + after);
turn(#{yaw: -0.3, pitch: -0.2}, 4);
expect(near([state().session.user.yaw, state().session.user.pitch], [0.0, -0.2], 0.0001), "back, and down 0.2");
