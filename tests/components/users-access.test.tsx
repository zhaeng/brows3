import { render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import UsersPage from '@/app/users/page';
import { rgwAdminApi } from '@/lib/tauri';
import { useProfileStore } from '@/store/profileStore';

vi.mock('@/lib/tauri', async importOriginal => ({
  ...await importOriginal<typeof import('@/lib/tauri')>(),
  rgwAdminApi: { listUsers: vi.fn() },
  iamApi: {
    listUserPolicies: vi.fn(),
    getUserPolicy: vi.fn(),
    putUserPolicy: vi.fn(),
  },
}));

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(rgwAdminApi.listUsers).mockResolvedValue(['admin']);
});

test('ordinary custom credentials do not expose user management', async () => {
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

  render(<UsersPage />);

  expect(await screen.findByText(/User management is disabled/)).toBeTruthy();
  expect(rgwAdminApi.listUsers).not.toHaveBeenCalled();
});

test('global administrator credentials can load users', async () => {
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

  render(<UsersPage />);

  await waitFor(() => expect(rgwAdminApi.listUsers).toHaveBeenCalledWith('admin'));
  expect(await screen.findByText('admin')).toBeTruthy();
});
