export const title = "Rolling Checkpoints and Async GPU Readback";

export const colors = {
  idle: "blue",
  capturing: "teal",
  draining: "orange",
  scrubbed: "purple",
};

function consumersLabel(v) {
  const c = v.clipsKept > 0;
  const b = v.bugsKept > 0;
  if (c && b) return "clips + bugs on";
  if (c) return "clips on";
  if (b) return "bugs on";
  return "clips and bugs off";
}

function seqLen(s) {
  return Array.isArray(s) ? s.length : Object.keys(s || {}).length;
}

function ringLabel(v) {
  const n = seqLen(v.completed);
  if (v.keptTicks === 0 && !v.drainingGpu) return "ring off";
  if (v.keptTicks === 0 && v.drainingGpu) return "ring off (draining stale GPU)";
  if (v.pending.active) return `ring on (pending @${v.pending.played}, ${n} saved)`;
  if (v.drainingGpu) return `ring on (draining stale GPU, ${n} saved)`;
  return `ring on (${n} saved)`;
}

export const state = (v) => {
  const parts = [consumersLabel(v), ringLabel(v)];
  if (v.scrubbedBack) parts.push(v.paused ? "scrubbed (paused)" : "scrubbed (resumed)");
  if (v.gpuMismatch) parts.push("GPU MISMATCH");
  if (v.prunedBadly) parts.push("BAD PRUNE");
  return parts.join(" / ");
};

export const group = (v) => {
  if (v.drainingGpu) return "draining";
  if (v.pending.active || v.gpuInFlight.active) return "capturing";
  if (v.scrubbedBack) return "scrubbed";
  return "idle";
};

export const step = (action, from, to) => {
  switch (action) {
    case "KeepClipsOn":
      return "enable clips";
    case "KeepClipsOff":
      return "disable clips (keep_clips(0))";
    case "KeepBugsOn":
      return "enable bug capture";
    case "KeepBugsOff":
      return "disable bug capture (keep_bugs(0))";
    case "ToggleRewind":
      return to.rewindCap > from.rewindCap ? "enable gameplay rewind" : "disable gameplay rewind";
    case "StepTick":
      return from.scrubbedBack ? "advance tick (diverge timeline)" : `advance to tick ${to.played}`;
    case "StartCapture":
      return `start async capture at tick ${to.played}`;
    case "GpuComplete":
      return "GPU readback finishes";
    case "GpuFail":
      return "GPU readback fails";
    case "PollCheckpoints":
      if (seqLen(to.completed) > seqLen(from.completed)) return "poll commits checkpoint";
      if (from.drainingGpu && !to.drainingGpu) return "poll discards stale GPU readback";
      if (from.pending.active && !to.pending.active) return "poll clears failed readback";
      return "poll (still pending)";
    case "PruneLog":
      return `prune input log to tick ${to.logStart}`;
    case "ScrubBack":
      return `scrub back to tick ${to.played}`;
    case "Resume":
      return "resume playback";
    case "EditState":
      return "edit state (clear ring)";
    case "LoadWorld":
      return seqLen(to.completed) > 0 ? "load world (with GPU baseline)" : "load world (CPU only)";
    case "ToggleManualRecord":
      return to.manualRec ? "start manual input recording" : "stop manual input recording";
    default:
      return action;
  }
};
