// Checks: record() writes what the user did as a script; replaying it (an
// import runs it) gives the app the same user again.
// app: probe
// server: skip
import "lib/probe" as probe;
probe::start();
let start = state().session.user;
let path = record("rec.rhai");
expect(path.ends_with("rec.rhai"), "recording to " + path);
controller("right", #{trigger: 0.6, thumbstick: [0.4, 0.0]});
frames(3);
turn(#{yaw: 0.25, pitch: 0.1}, 5);
walk([0.2, 0.0, -0.3], 4);
let r = record_stop();
expect(r.frames == 12, "twelve frames recorded: " + r.frames);
let end_user = state().session.user;
let end_cells = [probe::cell("left", "stick"), probe::cell("right", "trigger"), probe::cell("right", "stick")];
// Back to the start, then replay.
set_user(#{head: start.head.position, yaw: start.yaw, pitch: start.pitch});
release("right");
frames(2);
expect(probe::cell("right", "trigger")[0] == 0, "reset");
import "rec" as replay;
let u = state().session.user;
expect(near(u.head.position, end_user.head.position, 0.0001) && near(u.yaw, end_user.yaw, 0.0001), "the replay ends where the recording did: " + u.head.position);
expect([probe::cell("left", "stick"), probe::cell("right", "trigger"), probe::cell("right", "stick")] == end_cells, "the app reads the same");
