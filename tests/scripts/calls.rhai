// Checks: calls() and called(): the app's OpenXR calls as the Calls tab
// lists them, with their arguments and results.
// app: probe
// server: skip
import "lib/probe" as probe;
probe::start();
let ended = called("xrEndFrame");
frames(5);
expect(called("xrEndFrame") == ended + 5, "five more xrEndFrame: " + called("xrEndFrame"));
controller("right", #{trigger: 1.0});
frames(2);
let c = calls("xrApplyHapticFeedback");
expect(c.len() == 1, "one xrApplyHapticFeedback: " + c.len());
expect(c[0].result == "SUCCESS", "it succeeded: " + c[0].result);
expect(c[0].args.contains("/user/hand/right") && c[0].args.contains("amplitude: 0.8"), "its arguments: " + c[0].args);
let last = calls("xrEndFrame", 3);
expect(last.len() == 3 && last[0].per_frame, "the last three xrEndFrame, per-frame calls");
expect(calls("xrCreateSession").len() == 1, "one session created");
