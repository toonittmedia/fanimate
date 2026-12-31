# Bones and rigging

Bones let you pose a character instead of redrawing it. Rig it once, then animate it for the whole film.

## Add bones

1. **Layer › New Bone Layer**, then put your character's layers inside it.
2. Pick **Add Bone** and drag from the hips up to the head to draw a chain. Start new chains for arms and legs.
3. **Select Bone** moves bones into place. This is the rest pose, how the character stands when nothing is animated.

## Connect the artwork

- Select a part and a bone and press **Ctrl+B** to tie the part to that bone.
- **Ctrl+Shift+B** ties it smoothly to several bones, so elbows and knees bend instead of breaking.
- **W** lets you paint how strongly each bone pulls on the artwork.
- Pictures bend with bones too.

Short on time? **Edit › Assist › Auto-Rig Character** builds bones from your layer names: name layers like "head", "torso", "arm L", "leg R", and it does the rest. For a character drawn side on, call them "thigh near", "shin far", "foot near" and so on.

## Pose it

**Manipulate Bones** drags a hand and the arm follows (hold **Alt** to move one bone only). It stops at a pinned bone, or at a bone that others branch from, so the body stays put. To change one bone, use **Transform Bone**: drag it to turn it, its joint to move it, or its tip to stretch it. On frame 0 that changes the rig; on a later frame it animates it. Every pose you make on a frame is saved as a key.

## Hair, tails and cloth

Springs make loose parts swing as the body moves. In the **Bones** panel, pick the **Hair**, **Tail**, **Cloth** or **Ear** preset and bake the motion into keys. If you change the body later, press **Bake Again**.

## Save time with actions

- **Actions** are poses or moves you can reuse: a blink, a wave, a walk.
- **Smart Bones** fix things automatically: turn a dial bone and the head turns, or bend an elbow and the arm keeps its shape.
- Click a pose to put it on the current frame. Press **Place** on a move to put it on the timeline as a block in an **Actions** row. Drag the block to move it (hold **Alt** to copy), drag either end to repeat it, or hold **Ctrl** there to change its speed. While it plays it takes over the bones it moves, and it eases in and out of your keys.
- Double-click a block to edit its action on its own timeline. Every block of that action changes with it. Right-click a block to turn it into ordinary keys.
- **Controllers** are sliders and pads that drive a whole action from one control.
- Right-click an action and choose **Save to My Poses** to use it in any project, or **Copy to Rig** to put it on another character.
