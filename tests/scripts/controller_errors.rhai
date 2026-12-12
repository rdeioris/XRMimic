// Checks: a bad controller input or hand is an error with a clear message
// (caught here with try / catch), and the script goes on.
// app: probe
import "lib/probe" as probe;
probe::start();
let msg = "";
try { controller("right", #{tigger: 1.0}); } catch (e) { msg = e.to_string(); }
expect(msg.contains("no input \"tigger\""), "a misspelt input: " + msg);
msg = "";
try { controller("middle", #{trigger: 1.0}); } catch (e) { msg = e.to_string(); }
expect(msg.contains("middle"), "no such hand: " + msg);
msg = "";
try { controller("left", #{curls: [1.0]}); } catch (e) { msg = e.to_string(); }
expect(msg.contains("five numbers"), "curls need five: " + msg);
