// Smoke test for any OpenXR app or WebXR page: the session reaches FOCUSED,
// frames keep coming, and the app draws something (not one flat colour).
//
//   python xrmimic-test.py app examples\smoke.rhai -- C:\Path\To\App.exe
//   python xrmimic-test.py web examples\smoke.rhai http://localhost:8080/

require(wait_state("FOCUSED", 30000), "the session reaches FOCUSED");
let f0 = frame();
frames(60);
expect(frame() - f0 >= 60, "60 frames went through: " + (frame() - f0));

// A 12 x 12 grid of pixels across the left eye: at least two colours.
let size = eye_size();
let w = size[0];
let h = size[1];
let seen = [];
for i in 0..12 {
    for j in 0..12 {
        let q = pixel("left", w * (2 * i + 1) / 24, h * (2 * j + 1) / 24);
        let c = q[0] * 65536 + q[1] * 256 + q[2];
        if !seen.contains(c) { seen.push(c); }
    }
}
expect(seen.len() >= 2, "the left eye is not one flat colour (" + seen.len() + " colours in 144 samples)");
capture("smoke.png");
log("eye " + w + "x" + h + ", profile " + profile());
