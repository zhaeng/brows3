import { render, screen } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import Home from '@/app/page';
import { bucketApi, type BucketWithRegion } from '@/lib/tauri';
import { useProfileStore } from '@/store/profileStore';

const route = vi.hoisted(() => ({ params: 'view=discovery', push: vi.fn() }));
vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(route.params),
  useRouter: () => ({ push: route.push }),
}));
vi.mock('@/lib/tauri', async importOriginal => ({
  ...await importOriginal<typeof import('@/lib/tauri')>(),
  bucketApi: {
    listBucketsWithRegions: vi.fn(),
    refreshS3Client: vi.fn().mockResolvedValue(undefined),
    listBuckets: vi.fn(),
  },
}));

const bucket = (name: string, objectCount: number | null, versioning: BucketWithRegion['versioning']): BucketWithRegion => ({
  name,
  owner: 'tenant-user',
  region: 'us-east-1',
  creation_date: '2026-12-08T08:00:00.000000Z',
  object_count: objectCount,
  total_size: 2048,
  total_size_formatted: '2.00 KB',
  versioning,
});

beforeEach(() => {
  useProfileStore.setState({
    activeProfileId: 'admin',
    profiles: [{
      id: 'admin',
      name: 'Ceph Admin',
      credential_type: { type: 'CustomEndpoint', endpoint_url: 'https://rgw.example.com', access_key_id: 'key', secret_access_key: '' },
      is_global_admin: true,
      is_default: true,
    }],
  });
});

test('the bucket table renders the Objects and Versioning columns', async () => {
  vi.mocked(bucketApi.listBucketsWithRegions).mockResolvedValue([
    bucket('photos', 1234, 'enabled'),
    bucket('archive', 42, 'suspended'),
    bucket('scratch', null, 'disabled'),
    bucket('legacy', null, 'unknown'),
  ]);

  render(<Home />);

  expect(await screen.findByText('photos')).toBeTruthy();
  expect(screen.getByText('Objects')).toBeTruthy();
  expect(screen.getByText('Versioning')).toBeTruthy();
  expect(screen.getByText((1234).toLocaleString())).toBeTruthy();
  expect(screen.getByText('42')).toBeTruthy();
  expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(2);
  expect(screen.getByText('Enabled')).toBeTruthy();
  expect(screen.getByText('Suspended')).toBeTruthy();
  expect(screen.getByText('Disabled')).toBeTruthy();
  expect(screen.getByText('Unknown')).toBeTruthy();
  expect(bucketApi.listBucketsWithRegions).toHaveBeenCalledWith('admin');
});
