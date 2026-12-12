// Checks: head() places the head (position, yaw, pitch); the eyes follow at
// the IPD, and the app draws the controllers where they now project.
// app: probe
import "lib/probe" as probe;
probe::start();
let before = probe::find("left", probe::marker("right"));
require(before != (), "the right grip marker is in the left eye");
head(#{position: [0.5, 1.7, 0.2], yaw: 0.0, pitch: 0.0});
frames(2);
let u = state().session.user;
expect(near(u.head.position, [0.5, 1.7, 0.2], 0.001), "the head is there: " + u.head.position);
expect(near(u.eyes[0].position, [0.5 - 0.0315, 1.7, 0.2], 0.001), "the left eye half the IPD to the left: " + u.eyes[0].position);
expect(near(u.eyes[1].position, [0.5 + 0.0315, 1.7, 0.2], 0.001), "the right eye: " + u.eyes[1].position);
head(#{position: [0.0, 1.6, 0.0], yaw: 0.0, pitch: -0.2});
frames(2);
expect(near(state().session.user.pitch, -0.2, 0.001), "pitched down 0.2");
// Looking down, the controllers (held in front, below the eyes) move up in the picture.
let after = probe::find("left", probe::marker("right"));
require(after != (), "the marker is still in view");
expect(after[1] < before[1] - 20, "looking down moves the marker up: " + before + " -> " + after);
