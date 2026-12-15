// Smoke test for any OpenXR app or WebXR page: the session reaches FOCUSED,
// frames keep coming, and the app draws something (not one flat colour).
//
//   python xrmimic-test.py app examples\smoke.rhai -- C:\Path\To\App.exe
//   python xrmimic-test.py web examples\smoke.rhai http://localhost:8080/

require(wait_state("FOCUSED", 30000), "the session reaches FOCUSED");
let f0 = frame();
frames(60);
expect(frame() - f0 >= 60, "60 frames went through: " + (frame() - f0));

// A few pixels across the left eye: they must not all be the same.
let size = eye_size();
let w = size[0];
let h = size[1];
let first = pixel("left", w / 2, h / 2);
let differs = false;
for p in [[w / 4, h / 4], [w * 3 / 4, h / 4], [w / 4, h * 3 / 4], [w * 3 / 4, h * 3 / 4], [w / 2, h / 3]] {
    let q = pixel("left", p[0], p[1]);
    if q[0] != first[0] || q[1] != first[1] || q[2] != first[2] { differs = true; }
}
expect(differs, "the left eye is not one flat colour " + first);
capture("smoke.png");
log("eye " + w + "x" + h + ", profile " + profile());
