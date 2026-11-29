// Offline simulation of one virtual-gimbal axis (`vertistage_core::gimbal::Axis::step`) for the
// Pro "response curve" plot. It answers: if the subject jumps by `stepFraction` of the canvas
// width, how does the Green viewport follow it with these physics?

import type { GimbalParams } from "./types";

const RECENTER_FRACTION = 0.2;

export interface ResponseSample {
  t: number;
  /** Viewport centre, 0 = start position, 1 = the subject's new position. */
  pos: number;
  /** Subject position on the same scale. */
  target: number;
}

export interface ResponseSummary {
  samples: ResponseSample[];
  /** Seconds until the viewport stays within 5 % of the step. */
  settleSec: number | null;
  /** Largest overshoot past the target, as a fraction of the step. */
  overshoot: number;
}

/**
 * Simulates a step of `stepFraction × canvasWidth` pixels (and, with `walkSpeed`, a subject
 * that keeps walking at that fraction of the canvas per second) at 60 Hz for `seconds`.
 */
export function simulateStep(
  params: GimbalParams,
  {
    canvasWidth = 1920,
    cropWidth = 608,
    stepFraction = 0.25,
    walkSpeed = 0,
    seconds = 3,
  }: {
    canvasWidth?: number;
    cropWidth?: number;
    stepFraction?: number;
    walkSpeed?: number;
    seconds?: number;
  } = {},
): ResponseSummary {
  const dt = 1 / 60;
  const step = stepFraction * canvasWidth;
  const vmax = params.maxSpeed * canvasWidth;
  const amax = params.maxAccel * canvasWidth;
  const deadzone = params.deadzone * cropWidth;
  const min = -canvasWidth;
  const max = canvasWidth * 2;

  let pos = 0;
  let vel = 0;
  let integral = 0;
  let prevError = 0;
  let engaged = false;
  let settleSec: number | null = null;
  let overshoot = 0;
  const samples: ResponseSample[] = [];

  for (let i = 0; i <= seconds * 60; i++) {
    const t = i * dt;
    const targetVel = walkSpeed * canvasWidth;
    const target = step + targetVel * t;
    const error = target - pos;

    if (!engaged && Math.abs(error) > deadzone) {
      engaged = true;
    } else if (engaged && Math.abs(error) <= Math.max(deadzone * RECENTER_FRACTION, 0.5)) {
      engaged = false;
      integral = 0;
    }
    const effective = engaged ? error : 0;
    if (params.ki > 0) {
      const windup = vmax / params.ki;
      integral = Math.min(windup, Math.max(-windup, integral + effective * dt));
    } else {
      integral = 0;
    }
    const derivative = (effective - prevError) / dt;
    prevError = effective;

    let desired = params.kp * effective + params.ki * integral + params.kd * derivative;
    if (engaged) desired += params.feedforward * targetVel;
    const braking = Math.sqrt(2 * amax * Math.abs(error));
    const cap = desired * error > 0 ? Math.min(vmax, braking) : vmax;
    desired = Math.min(cap, Math.max(-cap, desired));
    const maxDv = amax * dt;
    vel += Math.min(maxDv, Math.max(-maxDv, desired - vel));
    pos = Math.min(max, Math.max(min, pos + vel * dt));

    samples.push({ t, pos: pos / step, target: target / step });
    if (walkSpeed === 0) {
      overshoot = Math.max(overshoot, pos / step - 1);
      const within = Math.abs(pos - step) <= 0.05 * step;
      if (within && settleSec === null) settleSec = t;
      if (!within) settleSec = null;
    }
  }
  return { samples, settleSec, overshoot: Math.max(0, overshoot) };
}
