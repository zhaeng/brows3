import { expect, test } from 'vitest';
import { bucketVersioningColor, bucketVersioningLabel, formatBucketObjectCount } from '@/lib/bucketDisplay';

test('object counts are rendered with locale separators', () => {
  expect(formatBucketObjectCount(0)).toBe('0');
  expect(formatBucketObjectCount(1234)).toBe((1234).toLocaleString());
  expect(formatBucketObjectCount(9876543210)).toBe((9876543210).toLocaleString());
});

test('missing object counts fall back to the em dash placeholder', () => {
  expect(formatBucketObjectCount(null)).toBe('—');
});

test('versioning states map to display labels', () => {
  expect(bucketVersioningLabel('enabled')).toBe('Enabled');
  expect(bucketVersioningLabel('suspended')).toBe('Suspended');
  expect(bucketVersioningLabel('disabled')).toBe('Disabled');
  expect(bucketVersioningLabel('unknown')).toBe('Unknown');
});

test('versioning colors highlight the notable states', () => {
  expect(bucketVersioningColor('enabled')).toBe('success.main');
  expect(bucketVersioningColor('suspended')).toBe('warning.main');
  expect(bucketVersioningColor('disabled')).toBe('text.secondary');
  expect(bucketVersioningColor('unknown')).toBe('text.secondary');
});
