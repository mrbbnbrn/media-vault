// The camera motions to choose from (the 3D menu, and the 3D settings window): their names, what each
// does, and in which group they are shown. How each one moves is motionPose's (depth.ts).

import type { MotionChoice } from './depth';

/** What the chooser offers: a motion, or Smart camera (its own setting, depthSmart). */
export type CameraChoice = MotionChoice | 'smart';

export interface MotionWords {
  id: CameraChoice;
  name: string;
  text: string;
}

export const MOTION_GROUPS: { name: string; motions: MotionWords[] }[] = [
  { name: 'Automatic and calm', motions: [
    { id: 'smart', name: 'Smart', text: 'Picks the movement that suits each picture: a slow arc round a person, a push into a landscape, along a panorama.' },
    { id: 'shuffle', name: 'Shuffle', text: 'A different movement for every picture.' },
    { id: 'breathe', name: 'Breathe', text: 'Barely there: a little closer and back, like breathing.' },
    { id: 'float', name: 'Float', text: 'Rocks softly, like lying in a boat.' },
    { id: 'drift', name: 'Drift', text: 'In and out with a slow sway, never quite still.' },
    { id: 'random', name: 'Wander', text: 'Roams about slowly and never repeats, like moving the mouse at random.' },
    { id: 'handheld', name: 'Handheld', text: 'Small, natural unrest, as if someone holds the camera.' },
    { id: 'settle', name: 'Settle', text: 'Glides into place once, then rests on the still picture.' },
  ] },
  { name: 'Film camera', motions: [
    { id: 'pushin', name: 'Push in', text: 'A long, slow move into the picture, then softly back.' },
    { id: 'pullback', name: 'Pull back', text: 'Starts close and slowly shows the whole scene.' },
    { id: 'slide', name: 'Slide', text: 'Glides sideways as if on rails, with a soft stop at each end.' },
    { id: 'crane', name: 'Crane', text: 'Rises over the scene while moving in, then comes down.' },
    { id: 'orbit', name: 'Orbit', text: 'Circles the subject: it stays, the world turns behind it.' },
    { id: 'vertigo', name: 'Vertigo', text: 'The film trick: the subject keeps its size while the background closes in.' },
    { id: 'lookaround', name: 'Look around', text: 'Looks from one spot, rests, then moves to the next.' },
    { id: 'swoop', name: 'Swoop', text: 'Sweeps through in a curve and leans into it, like a drone.' },
  ] },
  { name: 'Simple shapes', motions: [
    { id: 'circle', name: 'Circle', text: 'Round and round at an even pace.' },
    { id: 'infinity', name: 'Eight', text: 'Along a lying eight.' },
    { id: 'spiral', name: 'Spiral', text: 'Round and round, the circle slowly widening (coming closer) and narrowing.' },
    { id: 'pendulum', name: 'Pendulum', text: 'Swings along an arc.' },
    { id: 'side', name: 'Side to side', text: 'Left and right without stopping.' },
    { id: 'updown', name: 'Up and down', text: 'Up and down without stopping.' },
    { id: 'diagonal', name: 'Diagonal', text: 'From corner to corner.' },
    { id: 'zoom', name: 'In and out', text: 'Towards the picture and back, resting at the still picture in between.' },
  ] },
];

const BY_ID = new Map(MOTION_GROUPS.flatMap((g) => g.motions).map((m) => [m.id, m]));
export const motionWords = (id: CameraChoice): MotionWords => BY_ID.get(id) ?? BY_ID.get('random')!;
