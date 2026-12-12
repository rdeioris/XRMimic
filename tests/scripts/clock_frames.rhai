// Checks: the stepped clock: frames(n) lets exactly n frames through (the
// app's own frame count agrees), and nothing moves while the script waits.
// app: probe
import "lib/probe" as probe;
probe::start();
let c = state().session.clock;
expect(c.stepped && c.paused, "the script holds the clock: " + c);
let f0 = frame();
let app0 = probe::cell("left", "session")[2];
frames(7);
expect(frame() == f0 + 7, "seven frames: " + (frame() - f0));
expect(probe::cell("left", "session")[2] == (app0 + 7) % 250, "the app ended seven frames");
sleep(300);
expect(frame() == f0 + 7, "held: no frame while the script sleeps");
frames(1);
expect(frame() == f0 + 8, "one more");
