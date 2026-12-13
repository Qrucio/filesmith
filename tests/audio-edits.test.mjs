import assert from "node:assert/strict";
import { test } from "node:test";
import { editTimeline, frames, parseTime, sliceClips, timecode } from "../src/lib/audio-edits.ts";

test("selections spanning reordered and duplicated material use source frames", () => {
  const clips = [{start: 30,end: 45},{start: 5,end: 20},{start: 30,end:45}];
  assert.equal(frames(clips),45);
  assert.deepEqual(sliceClips(clips, 12, 33),[{start:42,end:45},{start:5,end:20},{start:30,end:33}]);
  assert.deepEqual(sliceClips(clips, 15, 30), [clips[1]]);
  assert.deepEqual(sliceClips(clips, 15, 15), []);
  assert.equal(frames(sliceClips(clips,0,27))+frames(sliceClips(clips,27,45)),45);
});

test("undo is bounded and a new edit after undo invalidates redo", () => {
  let track={clips:[{start:0,end:500}],past:[],future:[]};
  for(let i=1;i<80;i++) track=editTimeline(track,[{start:i,end:500}]);
  assert.equal(track.past.length,50);
  assert.equal(editTimeline(track,[]),track);
  assert.equal(editTimeline(track,track.clips),track);
  const undo=editTimeline(track,"undo");
  assert.deepEqual(editTimeline(undo,"redo"),track);
  const branch=editTimeline(undo,[{start:90,end:100}]);
  assert.equal(editTimeline(branch,"redo"),branch);
});

test("time fields round across minute boundaries and accept fractional seconds",()=>{
  assert.equal(timecode(59.9999),"1:00.000");
  assert.equal(parseTime("1:03.125"),63.125);
  assert.equal(parseTime(".25"),.25);
  assert.equal(parseTime("0,5"),.5);
  for (const invalid of ["-1","1s","1:2:3",""]) assert.ok(Number.isNaN(parseTime(invalid)));
});
