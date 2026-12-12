// Checks: on() hooks: "frame" runs once per frame, "haptic" on each pulse,
// "state" with the state at the start and on each change.
// app: probe
import "lib/probe" as probe;
probe::start();
let n = 0;
let pulses = [];
let seen = [];
on("frame", |f| { n += 1; });
on("haptic", |h| { pulses.push(h.hand + " " + h.count); });
on("state", |s| { seen.push(s); });
frames(10);
expect(n == 10, "the frame hook ran ten times: " + n);
controller("right", #{trigger: 1.0});
frames(3);
expect(pulses == ["right 1"], "the haptic hook saw the pulse: " + pulses);
presence(false);
frames(3);
presence(true);
frames(3);
expect(seen == ["FOCUSED", "VISIBLE", "FOCUSED"], "the state hook: " + seen);
