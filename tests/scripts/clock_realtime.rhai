// Checks: realtime() hands the clock back (frames come on their own),
// stepped() takes it again.
// app: probe
import "lib/probe" as probe;
probe::start();
realtime();
let f0 = frame();
for i in 0..100 {
    if frame() > f0 + 5 { break; }
    sleep(50);
}
expect(frame() > f0 + 5, "frames come on their own: " + (frame() - f0));
expect(!state().session.clock.paused, "the clock runs");
stepped();
let f1 = frame();
sleep(300);
expect(frame() <= f1 + 1, "held again: " + (frame() - f1));
frames(3);
expect(frame() >= f1 + 3, "and stepped");
