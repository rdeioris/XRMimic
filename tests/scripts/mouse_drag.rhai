// Checks: mouse drags and the wheel: a look drag turns the head, a pan drag
// moves it sideways, the wheel moves it forward along the gaze.
// app: probe
import "lib/probe" as probe;
probe::start();
drag("look", 100, 0);
frames(1);
expect(state().session.user.yaw < -0.05, "dragging right turns right: " + state().session.user.yaw);
drag("look", -100, 0);
frames(1);
expect(near(state().session.user.yaw, 0.0, 0.001), "and back");
drag("pan", 50, 0);
frames(1);
expect(state().session.user.head.position[0] < -0.01, "panning right moves the head left: " + state().session.user.head.position);
let z = state().session.user.head.position[2];
wheel(2);
frames(1);
expect(state().session.user.head.position[2] < z - 0.01, "the wheel moves forward: " + state().session.user.head.position);
let msg = "";
try { drag("spin", 1, 1); } catch (e) { msg = e.to_string(); }
expect(msg.contains("spin"), "an unknown drag: " + msg);
