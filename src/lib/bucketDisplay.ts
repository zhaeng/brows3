import type { BucketVersioningState } from '@/lib/tauri';

const versioningLabels: Record<BucketVersioningState, string> = {
  enabled: 'Enabled',
  suspended: 'Suspended',
  disabled: 'Disabled',
  unknown: 'Unknown',
};

// Objects counts come from Ceph Admin Ops usage stats; a null count means the
// listing had no reliable data (e.g. plain S3 ListBuckets).
export function formatBucketObjectCount(count: number | null): string {
  return count === null ? '—' : count.toLocaleString();
}

export function bucketVersioningLabel(versioning: BucketVersioningState): string {
  return versioningLabels[versioning] ?? 'Unknown';
}

export function bucketVersioningColor(versioning: BucketVersioningState): string {
  switch (versioning) {
    case 'enabled': return 'success.main';
    case 'suspended': return 'warning.main';
    default: return 'text.secondary';
  }
}
