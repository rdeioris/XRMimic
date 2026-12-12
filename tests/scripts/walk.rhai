// Checks: walk() moves the head by an exact offset over exact frames; the
// controllers come along (they are held), so their markers stay put.
// app: probe
import "lib/probe" as probe;
probe::start();
let m0 = probe::find("left", probe::marker("left"));
let f0 = frame();
walk([0.5, 0.0, -1.0], 20);
expect(frame() == f0 + 20, "twenty frames");
expect(near(state().session.user.head.position, [0.5, 1.6, -1.0], 0.001), "the head moved: " + state().session.user.head.position);
let g = state().session.user.controllers[0].grip.position;
expect(near(g, [0.5 - 0.18, 1.25, -1.35], 0.01), "the left grip came along: " + g);
expect(probe::find("left", probe::marker("left")) == m0, "the left marker did not move in the picture");
