// Checks: a failed expect() fails the report, with its message, and the
// script runs on to the end.
// app: probe
// expect: fail the trigger reads 1.0
// log: still running
import "lib/probe" as probe;
probe::start();
expect(probe::cell("right", "trigger")[0] == 250, "the trigger reads 1.0");
log("still running");
