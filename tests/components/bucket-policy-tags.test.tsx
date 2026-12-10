import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import Home from '@/app/page';
import { bucketApi } from '@/lib/tauri';
import { useProfileStore } from '@/store/profileStore';

const route = vi.hoisted(() => ({ params: 'view=discovery', push: vi.fn() }));
vi.mock('next/navigation', () => ({
  useSearchParams: () => new URLSearchParams(route.params),
  useRouter: () => ({ push: route.push }),
}));
vi.mock('@/lib/tauri', async importOriginal => {
  const actual = await importOriginal<typeof import('@/lib/tauri')>();
  return {
    ...actual,
    bucketApi: {
      ...actual.bucketApi,
      listBucketsWithRegions: vi.fn(),
      getBucketPolicy: vi.fn(),
      putBucketPolicy: vi.fn(),
      getBucketTags: vi.fn(),
      putBucketTags: vi.fn(),
    },
  };
});

beforeEach(() => {
  useProfileStore.setState({
    activeProfileId: 'a',
    profiles: [{
      id: 'a',
      name: 'Ceph',
      credential_type: { type: 'Environment' },
      region: 'us-east-1',
      is_default: true,
    }],
  });
  vi.mocked(bucketApi.listBucketsWithRegions).mockResolvedValue([{
    name: 'photos',
    owner: 'tenant-user',
    region: 'us-east-1',
    creation_date: '2026-12-08T08:00:00.000000Z',
    object_count: 4,
    total_size: 2048,
    total_size_formatted: '2.00 KB',
    versioning: 'enabled',
  }]);
});

test('the policy column opens the editor with formatted JSON', async () => {
  vi.mocked(bucketApi.getBucketPolicy).mockResolvedValue('{"Version":"2012-10-17","Statement":[{"Effect":"Allow"}]}');
  vi.mocked(bucketApi.putBucketPolicy).mockResolvedValue(undefined);

  render(<Home />);

  fireEvent.click(await screen.findByRole('button', { name: 'Edit bucket policy for photos' }));
  // Raw compact policy is pretty-printed with two-space indentation.
  await waitFor(() => expect((screen.getByLabelText('Policy JSON') as HTMLTextAreaElement).value).toBe(
    '{\n  "Version": "2012-10-17",\n  "Statement": [\n    {\n      "Effect": "Allow"\n    }\n  ]\n}',
  ));
  fireEvent.change(screen.getByLabelText('Policy JSON'), { target: { value: '{"Version":"2012-10-17","Statement":[]}' } });
  fireEvent.change(screen.getByLabelText('Type the bucket name to confirm'), { target: { value: 'photos' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save policy' }));

  await waitFor(() => expect(bucketApi.putBucketPolicy).toHaveBeenCalledWith(
    'photos', 'us-east-1', '{"Version":"2012-10-17","Statement":[]}',
    '{"Version":"2012-10-17","Statement":[{"Effect":"Allow"}]}', 'a',
  ));
  // The dialog closes after the save.
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
});

test('bucket tags can be edited and saved from the row menu', async () => {
  vi.mocked(bucketApi.getBucketTags).mockResolvedValue([{ key: 'env', value: 'staging' }]);
  vi.mocked(bucketApi.putBucketTags).mockResolvedValue(undefined);

  render(<Home />);

  fireEvent.click(await screen.findByRole('button', { name: 'Manage photos' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Manage bucket tags' }));
  await waitFor(() => expect((screen.getByLabelText('Tag key 1') as HTMLInputElement).value).toBe('env'));
  fireEvent.change(screen.getByLabelText('Tag value 1'), { target: { value: 'production' } });
  fireEvent.click(screen.getByRole('button', { name: 'Add tag' }));
  fireEvent.change(screen.getByLabelText('Tag key 2'), { target: { value: 'env' } });
  // Duplicate keys block saving.
  expect((screen.getByRole('button', { name: 'Save tags' }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.change(screen.getByLabelText('Tag key 2'), { target: { value: 'team' } });
  fireEvent.change(screen.getByLabelText('Tag value 2'), { target: { value: 'storage' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save tags' }));

  await waitFor(() => expect(bucketApi.putBucketTags).toHaveBeenCalledWith(
    'photos', 'us-east-1',
    [{ key: 'env', value: 'production' }, { key: 'team', value: 'storage' }],
    [{ key: 'env', value: 'staging' }],
    'a',
  ));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
});
