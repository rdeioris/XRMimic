// Checks: a failed require() ends the script there (what follows never runs),
// and the report fails with its message.
// app: probe
// expect: fail the app shows nothing at 999
// absent: never reached
import "lib/probe" as probe;
probe::start();
expect(true, "an ordinary check first");
require(frame() == 999, "the app shows nothing at 999");
expect(false, "never reached");
