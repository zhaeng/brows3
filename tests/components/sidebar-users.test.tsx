import { render, screen } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import Sidebar from '@/components/layout/Sidebar';
import { useProfileStore } from '@/store/profileStore';

vi.mock('next/navigation', () => ({
  useRouter: () => ({ push: vi.fn() }),
  usePathname: () => '/',
  useSearchParams: () => new URLSearchParams(),
}));
vi.mock('@/hooks/useBuckets', () => ({
  useBuckets: () => ({ buckets: [], isLoading: false, fetchBuckets: vi.fn() }),
}));

beforeEach(() => {
  useProfileStore.setState({ activeProfileId: null, profiles: [] });
});

test('sidebar hides Users for ordinary credentials', () => {
  useProfileStore.setState({
    activeProfileId: 'ordinary',
    profiles: [{
      id: 'ordinary',
      name: 'Ordinary Ceph',
      credential_type: { type: 'CustomEndpoint', endpoint_url: 'https://rgw.example.com', access_key_id: 'key', secret_access_key: '' },
      is_global_admin: false,
      is_default: true,
    }],
  });

  render(<Sidebar />);
  expect(screen.queryByText('Users')).toBeNull();
});

test('sidebar shows Users for a global administrator', () => {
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

  render(<Sidebar />);
  expect(screen.getByText('Users')).toBeTruthy();
});
