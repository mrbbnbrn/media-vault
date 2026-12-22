// The 3D choices in words: one name, one short line (menus) and one explanation
// each, so the viewer's 3D ▾ menu, the 3D settings window, Settings → AI & 3D and
// the Prepare 3D window all say the same thing. (What a place adds about itself,
// like "needs preparing again", it adds after the explanation.)

export interface Words {
  name: string;
  /** A few words, beside the name in a menu. */
  hint: string;
  /** The explanation, next to the setting (and when you point at the menu entry). */
  text: string;
}

/** Where everything else about 3D is (amounts, shapes, models), from anywhere in the viewer. */
export const SETTINGS_3D = '3D ▾ → 3D settings';

export const WORDS_3D = {
  motion: {
    name: 'Gentle 3D motion', hint: 'moves by itself',
    text: 'Pictures move gently in depth by themselves, the near things against the far ones, in slideshows and while a picture is just open. The movement carries on from one picture to the next.',
  },
  mouse: {
    name: '3D with the mouse', hint: 'follows your mouse',
    text: 'The picture moves in depth with your mouse. While it is on, it takes over from the gentle motion.',
  },
  moving: {
    name: '3D for GIFs and videos', hint: 'once they are prepared',
    text: 'Lets the gentle motion, the mouse and the beat work on GIFs and videos too. Each one has to be prepared once: 3D ▾ → Prepare 3D, or right-click it or its folder.',
  },
  beat: {
    name: '3D to the beat', hint: 'pulses with music',
    text: 'With music playing on the computer, the 3D picture pulses on each beat. Works with the gentle motion and with the mouse.',
  },
  wiggle: {
    name: 'Wiggle', hint: 'jumps between viewpoints',
    text: 'The camera jumps between a few viewpoints instead of gliding, the look of old 3D film cameras. While it is on, it replaces the gentle motion and the mouse on pictures. 3D ▾ → Save wiggle as GIF saves it.',
  },
  lift: {
    name: 'Lift-off', hint: 'the subject comes forward',
    text: 'The subject comes forward a little, with a soft shadow behind it. The background stays as it is.',
  },
  subjectOnly: {
    name: '3D only on the subject', hint: 'the background stays still',
    text: 'The background stays completely still; only the subject moves in 3D, with its own depth.',
  },
  focus: {
    name: 'Focus', hint: 'blurs what is nearer or farther',
    text: 'Like a camera lens: what is nearer or farther than the focus goes softly out of focus. Works on a still picture too.',
  },
  edges: {
    name: 'Sharper depth edges', hint: 'follows the outline',
    text: "The depth follows the subject's outline, so the subject and the background move apart cleanly instead of smearing at the edge.",
  },
  crisp: {
    name: 'Crisp edges', hint: 'clean cuts, filled in behind',
    text: "The depth model's own sharp edges are used, put exactly on the picture's edges, and what is behind every near thing is filled in, so edges no longer stretch. Takes over from Sharper depth edges and Depth softness. Each picture's depth is worked out once more for it.",
  },
  fillSharp: {
    name: 'Sharper fill', hint: 'looks closer at what it paints',
    text: "MI-GAN or LaMa paint from close-ups around the gap instead of the whole picture at once, and the photo's grain is added, so what is filled in looks less soft. A little slower, once per picture. For Layered 3D and Crisp edges.",
  },
  auto: {
    name: 'Auto strength', hint: 'as much as each picture can take',
    text: 'Each picture moves as much as it can take: calm ones up to half as much again, busy ones (leaves, crowds) down to half. Your amounts still count on top.',
  },
  smart: {
    name: 'Smart camera', hint: 'a movement that suits each picture',
    text: 'Picks the movement by what is in the picture: a slow arc round a person, a push into a landscape, along a panorama. Takes over from Motion shape while the gentle motion is on.',
  },
  sharp: {
    name: 'Real 3D (SHARP)', hint: 'an experiment',
    text: "Apple's SHARP turns the picture into a real 3D scene that can be seen a little from the side. The first time takes 10 to 20 seconds per picture (the 3D you know shows until then); the scene is then saved in the vault, about 23 MB each. Slideshows show it where it is saved already. Works with the gentle motion, the mouse and the smart camera; the other effects don't show in it.",
  },
  layered: {
    name: 'Layered 3D', hint: 'fills in behind the subject',
    text: 'The background is filled in behind the subject, so moving the camera shows background there instead of stretched edges.',
  },
  border: {
    name: 'Border fill', hint: 'paints around the picture',
    text: 'A thin border is painted around the picture, so the 3D needs less zoom or can move further. Plain edges such as black bars are simply carried on.',
  },
} satisfies Record<string, Words>;

/** The Prepare window's ticks say what the choice is and, after it, what it means for preparing. */
export const withNote = (w: Words, note: string) => `${w.text} ${note}`;
