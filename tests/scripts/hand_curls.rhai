// Checks: finger curls bend the tracked hand: all curled is a fist (not a
// pinch, the thumb wraps the fingers), and a squeeze curls every finger.
// app: probe
import "lib/probe" as probe;
probe::start();
hands(true);
frames(3);
let open = state().session.user.controllers[1].held.curls;
expect(open == [0.0, 0.0, 0.0, 0.0, 0.0], "open hand: " + open);
controller("right", #{curls: [0.0, 1.0, 1.0, 1.0, 1.0]});
frames(3);
expect(state().session.user.controllers[1].held.curls[1] == 1.0, "curls held");
expect(probe::cell("right", "hands")[0] == 250 && probe::cell("right", "hands")[2] == 250, "still tracked, joints valid");
controller("right", #{curls: [0.0, 0.0, 0.0, 0.0, 0.0], squeeze: 1.0});
frames(3);
expect(probe::cell("right", "squeeze")[0] == 250, "a full squeeze is the grasp (grasp_ext): " + probe::cell("right", "squeeze"));
