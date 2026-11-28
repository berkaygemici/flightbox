import { describe, expect, it } from 'vitest';
import { tokenAt } from '../components/IssueSearch';

describe('tokenAt', () => {
  it('finds the token under the cursor', () => {
    const q = 'is:unresolved os.na';
    expect(tokenAt(q, q.length)).toMatchObject({ key: null, value: 'os.na', start: 14 });
    expect(tokenAt('is:unre', 7)).toMatchObject({ key: 'is', value: 'unre', start: 0 });
    expect(tokenAt('!level:err', 10)).toMatchObject({ neg: true, key: 'level', value: 'err' });
  });
  it('keeps quoted values with spaces together', () => {
    const q = 'release:"My Game@1.0 be';
    expect(tokenAt(q, q.length)).toMatchObject({ key: 'release', value: 'My Game@1.0 be', start: 0 });
  });
});
