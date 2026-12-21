import test from 'node:test';
import assert from 'node:assert/strict';
import {requestedTier, routeModel, type RoutingModel} from '../src/model-router.ts';
const models: RoutingModel[] = [
  {id:'fast-model',tier:'fast',installed:true,canRun:true},
  {id:'deep-model',tier:'deep',installed:true,canRun:true},
];
test('auto is cheap and defaults to fast unless the request calls for more reasoning',()=>{
  assert.equal(requestedTier('Che tempo fa?', 'auto'),'fast');
  assert.equal(requestedTier('Give me a greeting', 'auto'),'fast');
  assert.equal(requestedTier('Confronta nel dettaglio queste opzioni', 'auto'),'deep');
  assert.equal(requestedTier('Think this through', 'auto'),'deep');
  assert.equal(requestedTier('In breve, analizza nel dettaglio', 'auto',true),'fast');
  assert.equal(requestedTier('What about plan B?', 'auto',true),'deep');
});
test('explicit tier settings win without changing personas',()=>{
  assert.equal(requestedTier('quick answer', 'deep'),'deep');
  assert.equal(requestedTier('Think carefully', 'fast'),'fast');
  assert.deepEqual(routeModel('deep', models),{kind:'model',id:'deep-model',tier:'deep',reason:'matched'});
});
test('missing or oversized deep models fall back without starting a download',()=>{
  for (const patch of [{installed:false},{canRun:false}]) {
    assert.deepEqual(routeModel('deep',[models[0],{...models[1],...patch}]),{kind:'model',id:'fast-model',tier:'fast',reason:'deep-unavailable'});
  }
  assert.deepEqual(routeModel('fast',[models[1]]),{kind:'unavailable',requested:'fast'});
  assert.deepEqual(routeModel('deep',[]),{kind:'unavailable',requested:'deep'});
});
