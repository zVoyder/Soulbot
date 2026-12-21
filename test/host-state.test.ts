import test from 'node:test';
import assert from 'node:assert/strict';
import {HostStatus} from '../src/host-state.ts';

test('enabled idle starts no runtime unless actually connected to an approved channel',()=>{
  const host=new HostStatus();
  host.setEnabled(true);
  assert.equal(host.state,'idle');
  assert.equal(host.joined(false),undefined);
  const started=host.joined(true)!; assert.equal(host.state,'warming');
  host.setEnabled(true); assert.equal(host.state,'warming');
  assert.equal(host.report(started.revision,'listening'),true);
  assert.equal(host.state,'listening');
});
test('leave and disable abort the runtime and ignore late status events',()=>{
  const host=new HostStatus();
  host.setEnabled(true);
  const old=host.joined(true)!;
  host.left();
  assert.equal(old.signal.aborted,true);
  assert.equal(host.state,'idle');
  assert.equal(host.report(old.revision,'speaking'),false);
  const active=host.joined(true)!;
  host.setEnabled(false);
  assert.equal(host.state,'disabled');
  assert.equal(active.signal.aborted,true);
  assert.equal(host.joined(true),undefined);
});
