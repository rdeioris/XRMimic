// Checks: a runtime error in a script fails it with the line number.
// app: probe
// expect: fail line 7
import "lib/probe" as probe;
probe::start();
let cells = [1, 2, 3];
let x = cells[10];
