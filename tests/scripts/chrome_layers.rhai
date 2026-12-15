// Checks: WebXR layers. The page asks for 'layers'; Chrome 158 on Windows
// does not grant it, so the page draws through an XRWebGLLayer and the
// headset window shows its picture. Where it is granted (Chrome 159 on
// Linux), the page adds a quad layer (40, 200, 120) straight ahead, which the
// window composites where straight ahead falls in the left eye (Quest 2's
// field of view is wider outwards, so right of the eye's middle).
// app: chrome
// features: layers
import "lib/webprobe" as web;
web::start();
let granted = web::rgb("left", "layers")[0] == 250;
log("layers granted: " + granted);
// The window's picture shows the page's cells: the left eye's session cell
// (column 0, row 2 of the left half) reads visible (red).
let w = web::window_at(0.0625, 0.5);
log("window at the left eye's session cell: " + w);
if granted {
    expect(web::reads("left", "layers", [250, 250, 250]), "a quad and a cylinder made: " + web::rgb("left", "layers"));
    // Straight ahead in the left eye, from its field of view (l, r, u, d).
    let f = state().device.fov[0];
    let ax = (-f[0]).tan() / ((-f[0]).tan() + f[1].tan());
    let ay = f[2].tan() / (f[2].tan() + (-f[3]).tan());
    let m = web::window_at(0.5 * ax, ay);
    expect(near([m[0], m[1], m[2]], [40, 200, 120], 8), "the quad straight ahead in the window: " + m);
} else {
    expect(web::reads("left", "layers", [0, 0, 0]), "not granted: " + web::rgb("left", "layers"));
    expect(w[0] > 200 && w[1] < 40, "the page's picture in the window: " + w);
}
