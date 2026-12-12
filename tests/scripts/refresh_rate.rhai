// Checks: XRMIMIC_REFRESH sets the display rate: the app's predicted frame
// period (13.9 ms at 72 Hz), and the stepped clock steps by it.
// app: probe
// env: XRMIMIC_REFRESH=72
import "lib/probe" as probe;
probe::start();
let c = state().session.clock;
expect(c.period_ns == 13888889, "a 72 Hz period: " + c.period_ns);
expect(probe::cell("left", "device")[0] == 139, "the app's frame period 13.9 ms: " + probe::cell("left", "device"));
