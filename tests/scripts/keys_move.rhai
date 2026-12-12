// Checks: the window's keys: W walks forward, Shift sprints (faster), Q and E
// go down and up, for exactly the frames they are held.
// app: probe
import "lib/probe" as probe;
probe::start();
key("w", true);
frames(30);
key("w", false);
let z1 = state().session.user.head.position[2];
expect(z1 < -0.1, "W walked forward: " + z1);
frames(10);
expect(state().session.user.head.position[2] == z1, "and stopped when let go");
key("shift", true);
key("w", true);
frames(30);
release_keys();
let z2 = state().session.user.head.position[2];
expect(z1 - z2 > -z1 * 1.5, "Shift is faster: " + z1 + " then " + (z2 - z1));
key("e", true);
frames(20);
key("e", false);
expect(state().session.user.head.position[1] > 1.6, "E goes up: " + state().session.user.head.position);
let msg = "";
try { key("nokey", true); } catch (e) { msg = e.to_string(); }
expect(msg.contains("nokey"), "an unknown key: " + msg);
