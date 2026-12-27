// Checks: the haptics' history numbers each pulse and stamps it with the
// stepped clock's time; the last one says how long it played.
// app: probe
import "lib/probe" as probe;
probe::start();
for i in 0..2 {
    controller("right", #{trigger: 1.0});
    frames(2);
    release("right");
    frames(2);
}
let h = haptics("right").history;
require(h.len() == 2, "two pulses: " + h);
expect(h[0].seq == 1 && h[1].seq == 2, "numbered from 1: " + h);
let apart = h[1].time_ns - h[0].time_ns;
expect(apart > 0 && apart % state().session.clock.period_ns == 0, "whole frames apart: " + apart + " ns");
frames(12);
let last = haptics("right").last;
expect(last.time_ns == h[1].time_ns, "the last is the second: " + last);
expect(last.played_ns == last.duration_ns, "it played to its end: " + last);
expect(haptics("right").stops == 0, "no stop sent");
