// Drive both controllers the way a player would and take a picture after
// each action; add checks for what your app should do in between.

require(wait_state("FOCUSED", 30000), "the session reaches FOCUSED");
frames(30);
log("interaction profile: " + profile());

// Point the right controller ahead at chest height, then pull the trigger.
put("right", #{position: [0.2, 1.3, -0.3], orientation: [0.0, 0.0, 0.0, 1.0]});
frames(5);
capture("ctl-0-aim.png");
controller("right", #{trigger: 1.0});
frames(10);
capture("ctl-1-trigger.png");
release("right");
frames(5);

// Grip, the face buttons and the thumbstick on the left.
controller("left", #{squeeze: 1.0});
frames(10);
capture("ctl-2-grip.png");
release("left");
controller("right", #{a: true});
frames(5);
release("right");
controller("left", #{thumbstick: [0.0, 1.0]});   // stick forward (locomotion in many apps)
frames(45);
release("left");
frames(5);
capture("ctl-3-stick.png");
put("right", ());                                // the controller back in the hand

// Did the app vibrate a controller? (WebXR in Chrome cannot.)
log("right haptics: " + haptics("right").count + ", left: " + haptics("left").count);
