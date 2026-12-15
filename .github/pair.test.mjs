import assert from 'node:assert/strict';
import test from 'node:test';
import { checkPR, findings, nextStep, reviewState } from './pair.mjs';

const user = { login: 'chatgpt-codex-connector[bot]' };
const sha = 'a'.repeat(40);
const summary = (status, has, head = sha) => ({
  user,
  body: '<!-- codex-review-state:v1 ' + JSON.stringify({
    code_review: { status, has_any_findings: has, commit_sha: head },
  }) + ' -->',
});

test('only a completed Codex review for this SHA can report a clean result', () => {
  const clean = summary('completed', false);
  assert.equal(reviewState([clean], sha), 'clean');
  assert.equal(reviewState([
    { ...clean, user: { login: 'someone-else' } },
    summary('completed', false, 'old'),
    summary('running', null),
    summary('completed', null),
  ], sha), 'waiting');
  assert.throws(() => reviewState([summary('failed', false)], sha));
});

test('corrections only receive original comments from the matching Codex review', () => {
  const comment = { user, original_commit_id: sha, path: 'file', original_line: 2, body: 'Bug' };
  const notes = findings([comment, { ...comment, in_reply_to_id: 2 },
    { ...comment, user: { login: 'other' } }, { ...comment, original_commit_id: 'old' }], sha);
  assert.deepEqual(notes, [{ path: 'file', line: 2, finding: 'Bug' }]);
});

test('one correction at most, no silent success with missing evidence', () => {
  const result = reviewState([summary('completed', true)], sha);
  assert.equal(nextStep(result, false, true), 'correct');
  assert.throws(() => nextStep(result, true, true));
  assert.throws(() => nextStep(result, false, false));
  assert.equal(nextStep('clean', true, false), 'done');
  assert.equal(nextStep('waiting', false, false), 'wait');
});

test('stop on a changed head, unexpected branch, fork, draft, closure or auto-merge', () => {
  const head = { ref: 'pair/issue-1-2', sha, repo: { full_name: 'my2791/mysync' } };
  const pr = { head, state: 'open', base: { ref: 'main' } };
  checkPR(pr, sha, head.ref);
  for (const change of [{ state: 'closed' }, { draft: true }, { auto_merge: {} },
    { head: { ...head, repo: null } }, { head: { ...head, sha: 'moved' } },
    { head: { ...head, ref: 'main' } }, { base: { ref: 'other' } }])
    assert.throws(() => checkPR({ ...pr, ...change }, sha, head.ref));
});
