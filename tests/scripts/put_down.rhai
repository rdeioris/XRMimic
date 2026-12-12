// Checks: put() puts a controller down at a pose in the room (it stays there
// when the head moves); put(hand, ()) picks it up again.
// app: probe
import "lib/probe" as probe;
probe::start();
let held = probe::find("left", probe::marker("left"));
put("left", #{position: [0.0, 1.6, -0.5], orientation: [0.0, 0.0, 0.0, 1.0]});
frames(2);
let c = state().session.user.controllers[0];
expect(c.put_down, "the left controller is put down");
expect(near(c.grip.position, [0.0, 1.6, -0.5], 0.001), "at the pose: " + c.grip.position);
// Straight ahead at eye height: right of centre in the left eye, left of it in the right eye.
let l = probe::find("left", probe::marker("left"));
let r = probe::find("right", probe::marker("left"));
expect(l != () && r != () && l[0] > 128 && r[0] < 128 && near(l[1], r[1], 2), "seen ahead by both eyes: " + l + " " + r);
walk([0.0, 0.0, 0.2], 4);
expect(near(state().session.user.controllers[0].grip.position, [0.0, 1.6, -0.5], 0.001), "it stays when the user walks");
put("left", ());
frames(2);
expect(!state().session.user.controllers[0].put_down, "picked up");
expect(probe::find("left", probe::marker("left")) == held, "back in the hand: " + probe::find("left", probe::marker("left")));
