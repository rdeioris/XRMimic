// Checks: XR_EXT_palm_pose: the app's palm pose is valid and about 3 cm from
// the grip, as the user's palm in state().
// app: probe
import "lib/probe" as probe;
probe::start();
let c = state().session.user.controllers[1];
let d = c.palm.position;
let g = c.grip.position;
let mm = ((d[0]-g[0])*(d[0]-g[0]) + (d[1]-g[1])*(d[1]-g[1]) + (d[2]-g[2])*(d[2]-g[2])).sqrt() * 1000.0;
log("palm to grip: " + mm + " mm");
let p = probe::cell("right", "palm");
expect(p[0] == 250, "the palm pose is valid: " + p);
expect(near(p[1], (mm * 5.0).round(), 3), "the app's palm is " + mm + " mm from the grip: " + p);
