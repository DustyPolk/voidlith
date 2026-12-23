------------------------ MODULE RollingCheckpoints ------------------------
(*
 * Formal model of voidlith's rolling WorldSave checkpoint ring, async GPU
 * readback, and shared InputLog pruning lifecycle. scripts/check.mjs runs TLC over
 * every reachable state with RollingCheckpoints.cfg; RollingCheckpoints.view.mjs
 * draws its paths for /statechart.
 *
 * A violation is a real bug when the Rust code does the same: fix the code, never
 * the invariant. When the code changes, change the action that mirrors it here.
 *
 * Mirrors:
 *   - src/save/checkpoint.rs                (CheckpointRing)
 *   - crates/voidlith-gfx/src/gpu_save.rs (GpuReadback)
 *   - src/engine.rs                         (step, poll_checkpoints,
 *                                            step_checkpoints_after_render,
 *                                            prune_input_log_for_checkpoints,
 *                                            edit_state, load_world, keep_rewind)
 *   - src/clips.rs                          (keep_clips, sync_clip_checkpoints)
 *   - src/bugs.rs                           (keep_bugs)
 *   - src/timeline.rs                       (LogRetention, prune_for_checkpoints,
 *                                            record_input, stop_recording, clear_history)
 *
 * Scaled bounds preserve every boundary of the ring math:
 *   - MIN_INTERVAL = 1, MAX_INTERVAL = 2, MIN_MAX_CP = 2
 *   - Base window = 1 -> interval = 1, max_checkpoints = 2 (fills, prunes, evicts by tick 3)
 *   - Expanded window = 2 (clips 1 + rewind 1) -> interval = 1, max_checkpoints = 3
 *     (exercises dynamic ring growth and shrink).
 *   - Immediate GPU readbacks (empty plan) are the zero-latency special case of
 *     StartCapture("pending") -> GpuComplete, so modeling "pending" -> "ready"/"failed"
 *     covers all poll outcomes.
 *)
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    MAX_PLAYED,     \* Upper bound on Time::played (3)
    MAX_GEN,        \* Upper bound on timeline divergence counter (1)
    HISTORY_WIN,    \* Debug time controls history window in model ticks (1)
    MIN_MAX_CP      \* Scaled MAX_CHECKPOINTS minimum (2)

MIN_INTERVAL == 1
MAX_INTERVAL == 2
BASE_WIN == 1

NO_PENDING == [active |-> FALSE, token |-> 0, played |-> 0, gen |-> 0]
NO_GPU == [active |-> FALSE, token |-> 0, gen |-> 0, status |-> "idle"]

VARIABLES
    \* Engine / Timeline state
    played,          \* sim.time.played()
    paused,          \* timeline.is_paused()
    clipsKept,       \* engine.clips.kept (0 or BASE_WIN)
    bugsKept,        \* engine.bugs.kept (0 or BASE_WIN)
    rewindCap,       \* timeline.rewind_capacity() (0 or 1)
    historyFloor,    \* oldest tick currently held in debug scrubber ring
    manualRec,       \* timeline.retention.manual.is_some()
    logStart,        \* InputLog::start_tick()
    timelineGen,     \* Monotonic generation bumped on diverge / edit / load
    timelineAt,      \* Function [0..MAX_PLAYED -> 0..MAX_GEN]: active timeline gen at each tick
    scrubbedBack,    \* True after scrub_to moved played earlier than the tip

    \* CheckpointRing state (src/save/checkpoint.rs)
    ringClipsKept,   \* CheckpointRing::clips_kept
    ringBugsKept,    \* CheckpointRing::bugs_kept
    keptTicks,       \* CheckpointRing::kept_ticks
    interval,        \* CheckpointRing::interval
    maxCp,           \* CheckpointRing::max_checkpoints
    nextCapture,     \* CheckpointRing::next_capture
    pending,         \* [active, token, played, gen]
    drainingGpu,     \* CheckpointRing::draining_gpu
    completed,       \* Seq of [played |-> Nat, gen |-> Nat]

    \* GpuReadback state (crates/voidlith-gfx/src/gpu_save.rs)
    gpuNextToken,    \* Alternating token in {1, 2} (at most 1 pending + 1 in-flight coexist)
    gpuInFlight,     \* [active, token, gen, status] ("idle"|"pending"|"ready"|"failed")

    \* Verification observer flags
    gpuMismatch,     \* Set TRUE if complete_pending ever pairs CPU and GPU from different gen or token
    prunedBadly      \* Set TRUE if pruning ever violated a consumer's retention promise

vars == <<
    played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
    manualRec, logStart, timelineGen, timelineAt, scrubbedBack,
    ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
    pending, drainingGpu, completed,
    gpuNextToken, gpuInFlight,
    gpuMismatch, prunedBadly
>>

\* ---------------------------------------------------------------------------
\* Pure helpers matching src/save/checkpoint.rs
\* ---------------------------------------------------------------------------

Max(a, b) == IF a >= b THEN a ELSE b
Min(a, b) == IF a <= b THEN a ELSE b
SatSub(a, b) == IF a >= b THEN a - b ELSE 0
DivCeil(a, b) == (a + b - 1) \div b

\* checkpoint_interval(kept_ticks) (src/save/checkpoint.rs:28)
CheckpointInterval(k) ==
    IF k = 0 THEN 0
    ELSE LET half == k \div 2 IN
         IF half < MIN_INTERVAL THEN MIN_INTERVAL
         ELSE IF half > MAX_INTERVAL THEN MAX_INTERVAL
         ELSE half

\* max_checkpoints_for(kept_ticks, interval) (src/save/checkpoint.rs:46)
MaxCheckpointsFor(k, iv) ==
    IF k = 0 \/ iv = 0 THEN 0
    ELSE Max(DivCeil(k, iv) + 1, MIN_MAX_CP)

DropFirst(seq, n) ==
    IF n = 0 THEN seq
    ELSE IF n >= Len(seq) THEN <<>>
    ELSE SubSeq(seq, n + 1, Len(seq))

\* Retain elements with cp.played < p (src/save/checkpoint.rs:255)
RECURSIVE RetainLt(_, _)
RetainLt(seq, p) ==
    IF seq = <<>> THEN <<>>
    ELSE LET h == Head(seq)
             t == RetainLt(Tail(seq), p)
         IN IF h.played < p THEN <<h>> \o t ELSE t

\* Pop trailing entries with cp.played >= p (src/save/checkpoint.rs:203)
RECURSIVE PopGe(_, _)
PopGe(seq, p) ==
    IF seq = <<>> THEN <<>>
    ELSE IF seq[Len(seq)].played >= p THEN PopGe(SubSeq(seq, 1, Len(seq) - 1), p)
    ELSE seq

\* CheckpointRing::push_completed (src/save/checkpoint.rs:200)
PushCompleted(seq, entry, mCp) ==
    LET trimmed == PopGe(seq, entry.played)
        limit == Max(mCp, MIN_MAX_CP)
        evicted == IF Len(trimmed) >= limit
                   THEN DropFirst(trimmed, Len(trimmed) + 1 - limit)
                   ELSE trimmed
    IN Append(evicted, entry)

\* CheckpointRing::prune_floor (src/save/checkpoint.rs:217)
HasPruneFloor(k, comp, nowPlayed) ==
    k > 0 /\ comp # <<>> /\ comp[1].played <= SatSub(nowPlayed, k)

\* CheckpointRing::needs_poll (src/save/checkpoint.rs:108)
NeedsPoll == pending.active \/ drainingGpu

\* CheckpointRing::should_capture (src/save/checkpoint.rs:163)
ShouldCapture ==
    keptTicks > 0 /\ ~pending.active /\ ~drainingGpu /\ played >= nextCapture

\* LogRetention::rolling_checkpoints (src/timeline.rs:275)
RollingOn(cOn, bOn) == cOn \/ bOn

\* CheckpointRing::set_window(newKept, curPlayed) (src/save/checkpoint.rs:130-159)
SetWindowEffect(newKept, curPlayed) ==
    LET iv == CheckpointInterval(newKept)
    IN IF newKept = 0 THEN
         [ keptTicks   |-> 0,
           interval    |-> 0,
           maxCp       |-> 0,
           nextCapture |-> 0,
           pending     |-> NO_PENDING,
           drainingGpu |-> IF pending.active THEN TRUE ELSE drainingGpu,
           completed   |-> <<>> ]
       ELSE
         LET newMax == MaxCheckpointsFor(newKept, iv)
             newComp == IF Len(completed) > newMax
                        THEN DropFirst(completed, Len(completed) - newMax)
                        ELSE completed
             wasDisabled == (keptTicks = 0)
             ceiling == Min(curPlayed + iv, MAX_PLAYED + 1)
             newNext == IF wasDisabled THEN ceiling ELSE Min(nextCapture, ceiling)
         IN [ keptTicks   |-> newKept,
              interval    |-> iv,
              maxCp       |-> newMax,
              nextCapture |-> newNext,
              pending     |-> pending,
              drainingGpu |-> drainingGpu,
              completed   |-> newComp ]

\* Engine::prune_input_log_for_checkpoints + Timeline::prune_for_checkpoints
\* (src/engine.rs:2142, src/timeline.rs:864)
PruneResult(nowPlayed, k, comp, isPaused, isManual, isRolling, hFloor, curLogStart) ==
    IF isPaused \/ isManual \/ ~isRolling \/ ~HasPruneFloor(k, comp, nowPlayed) THEN
        [logStart |-> curLogStart, bad |-> FALSE]
    ELSE
        LET floor == comp[1].played
            histBound == Min(SatSub(nowPlayed, HISTORY_WIN), hFloor)
            target == Min(floor, histBound)
            newStart == IF target > curLogStart THEN target ELSE curLogStart
            bad == (newStart > curLogStart) /\ (
                      isManual
                      \/ (newStart > histBound)
                      \/ (comp = <<>>)
                      \/ (newStart > comp[1].played)
                      \/ (newStart > SatSub(nowPlayed, k))
                   )
        IN [logStart |-> newStart, bad |-> bad]

\* ---------------------------------------------------------------------------
\* Initial state (Engine::new with debug time controls on, clips/bugs off)
\* ---------------------------------------------------------------------------

Init ==
    /\ played = 0
    /\ paused = FALSE
    /\ clipsKept = 0
    /\ bugsKept = 0
    /\ rewindCap = 0
    /\ historyFloor = 0
    /\ manualRec = FALSE
    /\ logStart = 0
    /\ timelineGen = 0
    /\ timelineAt = [t \in 0..MAX_PLAYED |-> 0]
    /\ scrubbedBack = FALSE
    /\ ringClipsKept = 0
    /\ ringBugsKept = 0
    /\ keptTicks = 0
    /\ interval = 0
    /\ maxCp = 0
    /\ nextCapture = 0
    /\ pending = NO_PENDING
    /\ drainingGpu = FALSE
    /\ completed = <<>>
    /\ gpuNextToken = 1
    /\ gpuInFlight = NO_GPU
    /\ gpuMismatch = FALSE
    /\ prunedBadly = FALSE

\* ---------------------------------------------------------------------------
\* Actions (1-to-1 with Rust entry points)
\* ---------------------------------------------------------------------------

\* Engine::keep_clips(BASE_WIN) (src/clips.rs:230-251)
KeepClipsOn ==
    /\ clipsKept = 0
    /\ LET newClips == BASE_WIN
           newRingClips == newClips + rewindCap
           eff == SetWindowEffect(Max(newRingClips, ringBugsKept), played)
       IN /\ clipsKept' = newClips
          /\ ringClipsKept' = newRingClips
          /\ keptTicks' = eff.keptTicks
          /\ interval' = eff.interval
          /\ maxCp' = eff.maxCp
          /\ nextCapture' = eff.nextCapture
          /\ pending' = eff.pending
          /\ drainingGpu' = eff.drainingGpu
          /\ completed' = eff.completed
    /\ UNCHANGED <<played, paused, bugsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack, ringBugsKept,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::keep_clips(0) (src/clips.rs): sync_clip_checkpoints() sets the clips window to 0,
\* so the ring keeps only what bugs need.
KeepClipsOff ==
    /\ clipsKept > 0
    /\ LET eff == SetWindowEffect(Max(0, ringBugsKept), played)
       IN /\ clipsKept' = 0
          /\ ringClipsKept' = 0
          /\ keptTicks' = eff.keptTicks
          /\ interval' = eff.interval
          /\ maxCp' = eff.maxCp
          /\ nextCapture' = eff.nextCapture
          /\ pending' = eff.pending
          /\ drainingGpu' = eff.drainingGpu
          /\ completed' = eff.completed
    /\ UNCHANGED <<played, paused, bugsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack, ringBugsKept,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::keep_bugs(BASE_WIN) (src/bugs.rs:190-197)
KeepBugsOn ==
    /\ bugsKept = 0
    /\ LET newBugs == BASE_WIN
           eff == SetWindowEffect(Max(ringClipsKept, newBugs), played)
       IN /\ bugsKept' = newBugs
          /\ ringBugsKept' = newBugs
          /\ keptTicks' = eff.keptTicks
          /\ interval' = eff.interval
          /\ maxCp' = eff.maxCp
          /\ nextCapture' = eff.nextCapture
          /\ pending' = eff.pending
          /\ drainingGpu' = eff.drainingGpu
          /\ completed' = eff.completed
    /\ UNCHANGED <<played, paused, clipsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack, ringClipsKept,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::keep_bugs(0) (src/bugs.rs:190-197)
KeepBugsOff ==
    /\ bugsKept > 0
    /\ LET eff == SetWindowEffect(Max(ringClipsKept, 0), played)
       IN /\ bugsKept' = 0
          /\ ringBugsKept' = 0
          /\ keptTicks' = eff.keptTicks
          /\ interval' = eff.interval
          /\ maxCp' = eff.maxCp
          /\ nextCapture' = eff.nextCapture
          /\ pending' = eff.pending
          /\ drainingGpu' = eff.drainingGpu
          /\ completed' = eff.completed
    /\ UNCHANGED <<played, paused, clipsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack, ringClipsKept,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::keep_rewind toggle (src/engine.rs:2218-2224)
\* sync_clip_checkpoints() gives the ring clips + rewind ticks, or 0 with clips off.
ToggleRewind ==
    /\ LET newRew == IF rewindCap = 0 THEN 1 ELSE 0
           newRingClips == IF clipsKept > 0 THEN clipsKept + newRew ELSE 0
           eff == SetWindowEffect(Max(newRingClips, ringBugsKept), played)
       IN /\ rewindCap' = newRew
          /\ ringClipsKept' = newRingClips
          /\ keptTicks' = eff.keptTicks
          /\ interval' = eff.interval
          /\ maxCp' = eff.maxCp
          /\ nextCapture' = eff.nextCapture
          /\ pending' = eff.pending
          /\ drainingGpu' = eff.drainingGpu
          /\ completed' = eff.completed
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack, ringBugsKept,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::step advancing 1 tick + discard_from(played_before + 1) (src/engine.rs:1908-1927)
StepTick ==
    /\ ~paused
    /\ played < MAX_PLAYED
    /\ (~scrubbedBack \/ timelineGen < MAX_GEN)
    /\ LET playedBefore == played
           nextPlayed == played + 1
           diverged == scrubbedBack
           newGen == IF diverged THEN timelineGen + 1 ELSE timelineGen
           newAt == IF diverged
                    THEN [t \in 0..MAX_PLAYED |-> IF t <= playedBefore THEN timelineAt[t] ELSE newGen]
                    ELSE timelineAt
           cut == playedBefore + 1
       IN /\ played' = nextPlayed
          /\ historyFloor' = Max(historyFloor, SatSub(nextPlayed, HISTORY_WIN))
          /\ timelineGen' = newGen
          /\ timelineAt' = newAt
          /\ scrubbedBack' = FALSE
          /\ IF keptTicks > 0 THEN
               \* CheckpointRing::discard_from(cut) (src/save/checkpoint.rs:253-268)
               LET hasCompGe == (completed # <<>>) /\ (completed[Len(completed)].played >= cut)
                   comp1 == IF hasCompGe THEN RetainLt(completed, cut) ELSE completed
                   next1 == IF hasCompGe THEN
                              LET fl == IF comp1 = <<>> THEN cut ELSE comp1[Len(comp1)].played + interval
                              IN Min(nextCapture, fl)
                            ELSE nextCapture
                   pendGe == pending.active /\ (pending.played >= cut)
               IN /\ completed' = comp1
                  /\ pending' = IF pendGe THEN NO_PENDING ELSE pending
                  /\ drainingGpu' = IF pendGe THEN TRUE ELSE drainingGpu
                  /\ nextCapture' = IF pendGe THEN Min(cut + interval, MAX_PLAYED + 1) ELSE next1
             ELSE
               UNCHANGED <<completed, pending, drainingGpu, nextCapture>>
    /\ UNCHANGED <<paused, clipsKept, bugsKept, rewindCap, manualRec, logStart,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::step_checkpoints_after_render capture start (src/engine.rs:2187-2196)
\* and GpuReadback::begin (crates/voidlith-gfx/src/gpu_save.rs:202-241)
StartCapture ==
    /\ ~paused
    /\ ShouldCapture
    /\ ~gpuInFlight.active
    /\ LET tok == gpuNextToken
           curGen == timelineAt[played]
       IN /\ gpuNextToken' = IF tok = 1 THEN 2 ELSE 1
          /\ gpuInFlight' = [active |-> TRUE, token |-> tok, gen |-> curGen, status |-> "pending"]
          /\ pending' = [active |-> TRUE, token |-> tok, played |-> played, gen |-> curGen]
          /\ nextCapture' = Min(played + interval, MAX_PLAYED + 1)
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, logStart, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp,
                   drainingGpu, completed, gpuMismatch, prunedBadly>>

\* Async GPU map_async callback completes (crates/voidlith-gfx/src/gpu_save.rs:236-238)
GpuComplete ==
    /\ gpuInFlight.active
    /\ gpuInFlight.status = "pending"
    /\ gpuInFlight' = [gpuInFlight EXCEPT !.status = "ready"]
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, logStart, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuMismatch, prunedBadly>>

\* Async GPU map_async callback fails (crates/voidlith-gfx/src/gpu_save.rs:237)
GpuFail ==
    /\ gpuInFlight.active
    /\ gpuInFlight.status = "pending"
    /\ gpuInFlight' = [gpuInFlight EXCEPT !.status = "failed"]
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, logStart, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuMismatch, prunedBadly>>

\* Engine::poll_checkpoints (src/engine.rs:2130-2138)
\* + GpuReadback::poll (crates/voidlith-gfx/src/gpu_save.rs:245-278)
\* + CheckpointRing::complete_pending / on_gpu_idle (src/save/checkpoint.rs:177-198)
PollCheckpoints ==
    /\ NeedsPoll
    /\ IF ~gpuInFlight.active THEN
         /\ pending' = NO_PENDING
         /\ drainingGpu' = FALSE
         /\ gpuNextToken' = 1
         /\ UNCHANGED <<completed, gpuInFlight, logStart, gpuMismatch, prunedBadly>>
       ELSE IF gpuInFlight.status = "pending" THEN
         UNCHANGED <<pending, drainingGpu, completed, gpuInFlight, gpuNextToken, logStart, gpuMismatch, prunedBadly>>
       ELSE IF gpuInFlight.status = "failed" THEN
         /\ gpuInFlight' = NO_GPU
         /\ gpuNextToken' = 1
         /\ pending' = NO_PENDING
         /\ drainingGpu' = FALSE
         /\ UNCHANGED <<completed, logStart, gpuMismatch, prunedBadly>>
       ELSE
         LET tok == gpuInFlight.token
             gGen == gpuInFlight.gen
         IN /\ gpuInFlight' = NO_GPU
            /\ IF pending.active /\ pending.token = tok THEN
                 LET newComp == PushCompleted(completed, [played |-> pending.played, gen |-> pending.gen], maxCp)
                     pr == PruneResult(played, keptTicks, newComp, paused, manualRec,
                                       RollingOn(clipsKept > 0, bugsKept > 0), historyFloor, logStart)
                 IN /\ completed' = newComp
                    /\ pending' = NO_PENDING
                    /\ drainingGpu' = FALSE
                    /\ gpuNextToken' = 1
                    /\ gpuMismatch' = (gpuMismatch \/ (pending.gen # gGen))
                    /\ logStart' = pr.logStart
                    /\ prunedBadly' = (prunedBadly \/ pr.bad)
               ELSE IF pending.active /\ pending.token # tok THEN
                 UNCHANGED <<pending, drainingGpu, completed, logStart, gpuNextToken, gpuMismatch, prunedBadly>>
               ELSE
                 /\ drainingGpu' = FALSE
                 /\ gpuNextToken' = 1
                 /\ UNCHANGED <<pending, completed, logStart, gpuMismatch, prunedBadly>>
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture>>

\* Engine::scrub_to (src/engine.rs:1641-1654): can only scrub to ticks in [historyFloor, played)
ScrubBack ==
    /\ played > historyFloor
    /\ \E t \in historyFloor..(played - 1) :
         /\ played' = t
         /\ paused' = TRUE
         /\ scrubbedBack' = TRUE
    /\ UNCHANGED <<clipsKept, bugsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuInFlight,
                   gpuMismatch, prunedBadly>>

\* Engine::resume (src/engine.rs:1622-1624)
Resume ==
    /\ paused
    /\ paused' = FALSE
    /\ UNCHANGED <<played, clipsKept, bugsKept, rewindCap, historyFloor, manualRec, logStart,
                   timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuInFlight,
                   gpuMismatch, prunedBadly>>

\* Engine::edit_state (src/engine.rs:1599-1611) -> checkpoints.clear(played)
EditState ==
    /\ timelineGen < MAX_GEN
    /\ (completed # <<>> \/ pending.active)
    /\ LET newGen == timelineGen + 1
       IN /\ timelineGen' = newGen
          /\ timelineAt' = [t \in 0..MAX_PLAYED |-> IF t < played THEN timelineAt[t] ELSE newGen]
          /\ scrubbedBack' = FALSE
          /\ pending' = NO_PENDING
          /\ drainingGpu' = IF pending.active THEN TRUE ELSE drainingGpu
          /\ completed' = <<>>
          /\ nextCapture' = IF keptTicks > 0 THEN Min(played + interval, MAX_PLAYED + 1) ELSE nextCapture
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, logStart,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::load_world (src/engine.rs:2342-2388) -> clear_history + reset_after_load
LoadWorld ==
    /\ timelineGen < MAX_GEN
    /\ (keptTicks > 0 \/ gpuInFlight.active)
    /\ \E hasGpu \in BOOLEAN :
         LET target == 1
             newGen == timelineGen + 1
         IN /\ played' = target
            /\ historyFloor' = target
            /\ timelineGen' = newGen
            /\ timelineAt' = [t \in 0..MAX_PLAYED |-> newGen]
            /\ scrubbedBack' = FALSE
            /\ logStart' = target
            /\ pending' = NO_PENDING
            /\ drainingGpu' = IF pending.active THEN TRUE ELSE drainingGpu
            /\ IF keptTicks > 0 THEN
                 IF hasGpu THEN
                   /\ completed' = <<[played |-> target, gen |-> newGen]>>
                   /\ nextCapture' = Min(target + interval, MAX_PLAYED + 1)
                 ELSE
                   /\ completed' = <<>>
                   /\ nextCapture' = target
               ELSE
                 /\ completed' = <<>>
                 /\ nextCapture' = nextCapture
    /\ UNCHANGED <<paused, clipsKept, bugsKept, rewindCap, manualRec,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp,
                   gpuNextToken, gpuInFlight, gpuMismatch, prunedBadly>>

\* Engine::record_input / stop_recording (src/timeline.rs:799-827)
\* Tested when pruning could fire (completed non-empty) so it does not double every idle state.
ToggleManualRecord ==
    /\ (manualRec \/ completed # <<>>)
    /\ manualRec' = ~manualRec
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   logStart, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuInFlight,
                   gpuMismatch, prunedBadly>>

\* Engine::step_checkpoints_after_render trailing prune (src/engine.rs:2202)
PruneLog ==
    /\ keptTicks > 0
    /\ LET pr == PruneResult(played, keptTicks, completed, paused, manualRec,
                             RollingOn(clipsKept > 0, bugsKept > 0), historyFloor, logStart)
       IN /\ (pr.logStart > logStart \/ pr.bad)
          /\ logStart' = pr.logStart
          /\ prunedBadly' = (prunedBadly \/ pr.bad)
    /\ UNCHANGED <<played, paused, clipsKept, bugsKept, rewindCap, historyFloor,
                   manualRec, timelineGen, timelineAt, scrubbedBack,
                   ringClipsKept, ringBugsKept, keptTicks, interval, maxCp, nextCapture,
                   pending, drainingGpu, completed, gpuNextToken, gpuInFlight,
                   gpuMismatch>>

Next ==
    \/ KeepClipsOn
    \/ KeepClipsOff
    \/ KeepBugsOn
    \/ KeepBugsOff
    \/ ToggleRewind
    \/ StepTick
    \/ StartCapture
    \/ GpuComplete
    \/ GpuFail
    \/ PollCheckpoints
    \/ PruneLog
    \/ ScrubBack
    \/ Resume
    \/ EditState
    \/ LoadWorld
    \/ ToggleManualRecord

Spec == Init /\ [][Next]_vars

\* ---------------------------------------------------------------------------
\* Invariants (promises the engine makes)
\* ---------------------------------------------------------------------------

\* 1. Rule R9 (zero-cost when inactive): when both clips and bugs are off, the
\*    checkpoint ring must be disabled with no completed saves retained.
OffMeansInactive ==
    (clipsKept = 0 /\ bugsKept = 0) => (keptTicks = 0 /\ completed = <<>>)

\* 2. No mismatched CPU+GPU splice: a completed checkpoint never pairs a CPU
\*    snapshot with a GPU readback from a different timeline generation or token.
NoGpuMismatch ==
    ~gpuMismatch

\* 3. No stale timeline checkpoints: every completed checkpoint belongs to the
\*    active timeline at its played tick, and once not sitting behind a scrubbed
\*    moment, no completed checkpoint lies in the future past played.
NoStaleTimelineCheckpoint ==
    /\ \A i \in 1..Len(completed) :
         completed[i].gen = timelineAt[completed[i].played]
    /\ (~scrubbedBack) => \A i \in 1..Len(completed) : completed[i].played <= played

\* 4. Completed checkpoints are strictly increasing by played and bounded by capacity.
CompletedOrderedAndBounded ==
    /\ \A i \in 1..(Len(completed) - 1) : completed[i].played < completed[i + 1].played
    /\ IF keptTicks = 0
       THEN Len(completed) = 0
       ELSE Len(completed) <= Max(maxCp, MIN_MAX_CP)

\* 5. Pending and draining_gpu never overlap, and every pending capture matches
\*    the in-flight GPU token (or the GPU already went idle/failed awaiting poll).
NoReadbackOverlap ==
    /\ ~(pending.active /\ drainingGpu)
    /\ (pending.active /\ gpuInFlight.active) => (pending.token = gpuInFlight.token)

\* 6. Safe shared InputLog pruning: pruning never drops frames needed by manual
\*    recording, debug history, or the oldest completed checkpoint / active window.
SafeInputPruning ==
    ~prunedBadly

=============================================================================
