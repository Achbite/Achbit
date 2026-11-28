import type { BuiltinPet } from './catalog';
import type { RunProjectionStatus } from '@achbit/protocol';
import type { ComposerPetInput, ComposerPetPose } from '../types';

type Point = readonly [number, number];
interface Motion {
  octopus: boolean;
  beat: number;
  step: number;
  speed: number;
  look: number;
  scratch: number;
  flight: number;
  play: number;
  catchAt: Point;
  holdAt: Point;
}

// Distances in the sprite are native pixels. Travel speed is in CSS pixels per second.
const feiwan: Motion = { octopus: true, beat: 300, step: 185, speed: 192, look: 1430, scratch: 235, flight: 630, play: 1830, catchAt: [2.5,6.5], holdAt: [4.5,8.5] };
const jiangyuan: Motion = { octopus: true, beat: 610, step: 265, speed: 138, look: 1880, scratch: 345, flight: 810, play: 2190, catchAt: [2.5,9.5], holdAt: [3.5,11.5] };
// Ball anchors below use the original 24 by 20 coordinate space for all skins.
const feiwanShortArms: Motion = { ...feiwan, catchAt: [2.4,7.2], holdAt: [3.2,8.8] };
const jiangyuanShortArms: Motion = { ...jiangyuan, catchAt: [2.4,7.2], holdAt: [3.2,8.8] };
export const motions: Record<BuiltinPet | 'custom', Motion> = {
  feiwan, 'feiwan-square': feiwanShortArms, 'feiwan-round': feiwanShortArms,
  jiangyuan, 'jiangyuan-square': jiangyuanShortArms, 'jiangyuan-round': jiangyuanShortArms,
  ahuang:   { octopus: false, beat: 350, step: 122, speed: 244, look: 1440, scratch: 245, flight: 570, play: 1940, catchAt: [3.7,5.4], holdAt: [3.3,5.1] },
  sixi:     { octopus: false, beat: 350, step: 196, speed: 165, look: 1580, scratch: 215, flight: 690, play: 1850, catchAt: [3.2,13.5], holdAt: [6.5,13.5] },
  huajuan:  { octopus: false, beat: 350, step: 165, speed: 201, look: 1520, scratch: 270, flight: 650, play: 1990, catchAt: [3,13.5], holdAt: [6.4,13.5] },
  custom:   { octopus: false, beat: 350, step: 180, speed: 180, look: 1500, scratch: 245, flight: 650, play: 1900, catchAt: [4,13.5], holdAt: [8,13.5] },
};
export type PetMotionId = keyof typeof motions;
const cycle = [0, 1, 2, 1];
type RunActivity = NonNullable<ComposerPetInput['activity']>;
export type PetBaseline = 'rest' | RunActivity;
export type PerchPose = ComposerPetPose | RunActivity;
export function baselineForRun(status?: RunProjectionStatus): PetBaseline {
  if (status === 'waiting') return 'waiting';
  if (status === 'running' || status === 'releasing') return 'working';
  return 'rest';
}

export function skinPose(pose: PerchPose): Pick<ComposerPetInput, 'pose' | 'activity'> {
  if (pose === 'working') return { pose: 'alert', activity: pose };
  if (pose === 'waiting') return { pose: 'look', activity: pose };
  return { pose };
}

export function activityBeat(id: PetMotionId, pose: RunActivity) {
  return pose === 'working' ? motions[id].beat * 2 : 1600;
}

export function poseFrame(id: PetMotionId, pose: PerchPose, ms: number, reduced: boolean): number {
  const m = motions[id];
  switch (pose) {
    case 'working': return reduced ? 0 : Math.floor(ms / activityBeat(id, pose)) % 2;
    case 'waiting': return reduced ? 2 : 1 + Math.floor(ms / activityBeat(id, pose)) % 2;
    case 'rest': return !reduced && ms % 3100 >= 2920 ? 1 : 0;
    case 'alert': case 'happy': return reduced ? 0 : Math.floor(ms / (m.beat + (pose === 'happy' ? 80 : 0))) % 2;
    case 'sleep': return reduced ? 0 : Math.floor(ms / 1050) % 2;
    case 'look': return reduced || ms >= m.look * .51 ? 2 : ms >= m.look * .23 ? 1 : 0;
    case 'scratch':
      if (reduced) return 2;
      if (id === 'ahuang' || id === 'huajuan') return ms < m.scratch ? 0 : [1, 2, 2, 1][Math.floor(ms / m.scratch - 1) % 4];
      return cycle[Math.floor(ms / m.scratch) % 4];
    case 'travel': return reduced ? 1 : cycle[Math.floor(ms / m.step) % 4];
    case 'play': return reduced || ms >= m.flight + 270 ? 2 : ms >= m.flight * .68 ? 1 : 0;
  }
}

const extraRows = ['look', 'scratch', 'travel', 'play'];
export function atlasCell(id: BuiltinPet, pose: ComposerPetPose, frame: number) {
  const row = extraRows.indexOf(pose);
  if (row >= 0) return { sheet: 'play', col: frame, row, cols: 3, rows: 4 };
  const rows = motions[id].octopus ? 4 : 3;
  const baseRow = pose === 'sleep' ? rows - 1 : pose === 'rest' ? 0 : pose === 'happy' && motions[id].octopus ? 2 : 1;
  return { sheet: 'base', col: pose === 'happy' ? 1 - frame : frame, row: baseRow, cols: 2, rows };
}

export const clamp = (n: number, low: number, high: number) => Math.max(low, Math.min(high, n));
const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const arc = (t: number, height: number) => 4 * t * (1 - t) * height;

// Coordinates are the center of the ball, measured from the left edge and upwards from the rim.
export function ballPosition(id: PetMotionId, age: number, reduced: boolean, x: number, width: number, facing: number) {
  const m = motions[id];
  const unit = m.octopus ? 2.5 : 2;
  const toRim = ([cx, cy]: Point) => ({ x: x + (12 - cx) * unit * facing, y: (16 - cy) * unit });
  const first = toRim(m.catchAt), last = toRim(m.holdAt);
  if (reduced) return last;
  if (age < m.flight) {
    const t = age / m.flight;
    const start = clamp(x + facing * Math.min(120, width * .31), 6, width - 6);
    return { x: mix(start, first.x, t), y: mix(6, first.y, t) + arc(t, 30) };
  }
  const contact = age - m.flight;
  if (id === 'ahuang') {
    const t = clamp((contact - 80) / 680, 0, 1);
    const end = clamp(first.x + facing * Math.min(62, width * .18), 6, width - 6);
    return { x: mix(first.x, end, t), y: mix(first.y, 5, t) + arc(t, 24) + arc(clamp((contact - 760) / 300, 0, 1), 6) };
  }
  const t = clamp((contact - 60) / (id.startsWith('jiangyuan') ? 460 : 300), 0, 1);
  return { x: mix(first.x, last.x, t), y: mix(first.y, last.y, t) + (id === 'feiwan' ? arc(t, 2) : 0) };
}
