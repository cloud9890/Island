import {test} from "node:test";
import assert from "node:assert/strict";
import {clipboardActions, activeSessions, makeDeskTools} from "../dist/assets/deskTools.js";

const en = (_, text) => text;
const values = input => clipboardActions(input, en).map(a => a.value);

test("clean links retain raw query encoding, order and fragments", () => {
  assert.deepEqual(values("https://example.org/f?utm_source=x&q=a%20b&q=z+1&FBCLID=z#top"),
    ["https://example.org/f?q=a%20b&q=z+1#top","example.org"]);
  assert.deepEqual(values("https://example.org/#?utm_campaign=hi"), ["example.org"]);
  assert.deepEqual(values("https://example.org/?gclid=123"), ["https://example.org/","example.org"]);
  assert.deepEqual(values("javascript:alert(1)"), []);
});

test("JSON transformations preserve string escapes, numeric literals and repeated keys", () => {
  const json = '{"id":9007199254740993,"id":1e30,"list":[{},[],{"key":"a \\" b"}]}';
  const [pretty] = values(json);
  assert.ok(pretty.includes('\n  "id": 9007199254740993,'));
  assert.deepEqual(values(pretty), [json]);
  assert.deepEqual(values("{bad}"), []);
  assert.deepEqual(values("[".repeat(60) + "0" + "]".repeat(60)), []);
});

test("color, email, phone and text actions", () => {
  assert.deepEqual(values("#Fa0"), ["rgb(255, 170, 0)"]);
  assert.deepEqual(values("rgb(255, 170, 0)"), ["#FFAA00"]);
  assert.deepEqual(values("rgb(256, 0, 0)"), []);
  assert.deepEqual(values("hello@example.com"), ["example.com"]);
  assert.deepEqual(values("+91 (987) 654-3210"), ["+919876543210"]);
  assert.deepEqual(values(" a   b\nc "), ["a b\nc","a b c"]);
  assert.deepEqual(values(null), []);
  assert.deepEqual(values("a".repeat(65537)), []);
});

test("dashboard expires completed and inactive sessions independently", () => {
  const list = [{state:"done", updatedAt:10}, {state:"working", updatedAt:0}, {state:"waiting", updatedAt:1000}];
  assert.deepEqual(activeSessions(list, 30011), list.slice(1));
  assert.deepEqual(activeSessions(list, 1200001), list.slice(2));
});

test("screen questions close before capture and attach to a draft without sending", () => {
  const events = [];
  const ui = {close:()=>events.push("close"),open:(by,tab)=>events.push(tab)};
  const state = {pending:[], draft:"Existing question", say:()=>{}, attachData:(name,data)=>events.push([name,data])};
  const api = {captureStart:async mode => events.push(mode)};
  const tools = makeDeskTools({},api,{getState:()=>ui,setState:()=>{}},{getState:()=>state},en,
    fn=>fn(), service=>events.push(service));
  tools.ask();
  tools.receive("selected");
  assert.deepEqual(events, ["close","ask","island","chat",["Screen selection.jpg","selected"]]);
  assert.equal(state.draft, "Existing question");
  state.pending = Array(3).fill({kind:"image"});
  tools.ask();
  assert.deepEqual(events.slice(5), ["island","chat"]);
});
