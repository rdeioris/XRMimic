// Checks: the stepped clock reaches the page: each frame the script lets
// through advances the page's frame time (requestAnimationFrame's time) by
// exactly one display period (90 Hz on Quest 2), however long it takes.
// app: chrome
import "lib/webprobe" as web;
web::start();
let t0 = web::rgb("left", "time");
frames(18);
let t1 = web::rgb("left", "time");
// 18 frames of 11.11 ms: 200 ms, 50 in the cell (ms / 4, rounded).
expect(near((t1[0] - t0[0] + 250) % 250, 50, 1), "200 ms of page time in 18 frames: " + t0 + " -> " + t1);
expect((t1[1] - t0[1] + 250) % 250 == 36, "18 page frames: " + t0 + " -> " + t1);
sleep(500);
frames(9);
let t2 = web::rgb("left", "time");
expect(near((t2[0] - t1[0] + 250) % 250, 25, 1), "half a second of wall time and 9 frames are 100 ms of page time: " + t1 + " -> " + t2);
