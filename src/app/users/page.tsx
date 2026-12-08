'use client';

import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Alert,
  Box,
  Button,
  CircularProgress,
  Divider,
  List,
  ListItemButton,
  ListItemText,
  Paper,
  TextField,
  Typography,
} from '@mui/material';
import { Refresh as RefreshIcon, Save as SaveIcon } from '@mui/icons-material';
import { iamApi, rgwAdminApi } from '@/lib/tauri';
import { useProfileStore } from '@/store/profileStore';
import { toast } from '@/store/toastStore';

function readablePolicy(value: string): string {
  try {
    return JSON.stringify(JSON.parse(value), null, 2);
  } catch {
    return value;
  }
}

export default function UsersPage() {
  const activeProfileId = useProfileStore(state => state.activeProfileId);
  const profiles = useProfileStore(state => state.profiles);
  const activeProfile = useMemo(
    () => profiles.find(profile => profile.id === activeProfileId),
    [profiles, activeProfileId],
  );
  const canManageUsers = activeProfile?.credential_type.type === 'CustomEndpoint'
    && activeProfile.is_global_admin === true;
  const [users, setUsers] = useState<string[]>([]);
  const [selectedUser, setSelectedUser] = useState('');
  const [policies, setPolicies] = useState<string[]>([]);
  const [selectedPolicy, setSelectedPolicy] = useState('');
  const [policy, setPolicy] = useState('');
  const [originalPolicy, setOriginalPolicy] = useState('');
  const [loadingUsers, setLoadingUsers] = useState(false);
  const [loadingPolicies, setLoadingPolicies] = useState(false);
  const [loadingPolicy, setLoadingPolicy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const userRequest = useRef(0);
  const policyRequest = useRef(0);

  const loadUsers = async () => {
    if (!activeProfileId || !canManageUsers) return;
    userRequest.current += 1;
    policyRequest.current += 1;
    const profileId = activeProfileId;
    setLoadingUsers(true);
    setError('');
    setSelectedUser('');
    setPolicies([]);
    setSelectedPolicy('');
    setPolicy('');
    try {
      const result = await rgwAdminApi.listUsers(profileId);
      if (useProfileStore.getState().activeProfileId !== profileId) return;
      setUsers(result);
    } catch (error) {
      if (useProfileStore.getState().activeProfileId === profileId) {
        setUsers([]);
        setError(error instanceof Error ? error.message : String(error));
      }
    } finally {
      if (useProfileStore.getState().activeProfileId === profileId) setLoadingUsers(false);
    }
  };

  useEffect(() => {
    void loadUsers();
    // loadUsers intentionally tracks the selected profile and its admin mode.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeProfileId, canManageUsers]);

  const selectUser = async (userName: string) => {
    if (!activeProfileId) return;
    const requestId = ++userRequest.current;
    policyRequest.current += 1;
    const profileId = activeProfileId;
    setSelectedUser(userName);
    setPolicies([]);
    setSelectedPolicy('');
    setPolicy('');
    setError('');
    setLoadingPolicies(true);
    try {
      const result = await iamApi.listUserPolicies(userName, profileId);
      if (useProfileStore.getState().activeProfileId !== profileId || userRequest.current !== requestId) return;
      setPolicies(result);
    } catch (error) {
      if (userRequest.current === requestId) setError(error instanceof Error ? error.message : String(error));
    } finally {
      if (useProfileStore.getState().activeProfileId === profileId && userRequest.current === requestId) setLoadingPolicies(false);
    }
  };

  const selectPolicy = async (policyName: string) => {
    if (!activeProfileId || !selectedUser) return;
    const requestId = ++policyRequest.current;
    const profileId = activeProfileId;
    const userName = selectedUser;
    setSelectedPolicy(policyName);
    setPolicy('');
    setOriginalPolicy('');
    setError('');
    setLoadingPolicy(true);
    try {
      const result = await iamApi.getUserPolicy(userName, policyName, profileId);
      if (useProfileStore.getState().activeProfileId !== profileId || policyRequest.current !== requestId) return;
      setOriginalPolicy(result);
      setPolicy(readablePolicy(result));
    } catch (error) {
      if (policyRequest.current === requestId) setError(error instanceof Error ? error.message : String(error));
    } finally {
      if (useProfileStore.getState().activeProfileId === profileId && policyRequest.current === requestId) setLoadingPolicy(false);
    }
  };

  const savePolicy = async () => {
    if (!activeProfileId || !selectedUser || !selectedPolicy || saving) return;
    try {
      const parsed = JSON.parse(policy);
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error();
    } catch {
      setError('Enter a valid JSON policy object.');
      return;
    }
    setSaving(true);
    setError('');
    try {
      await iamApi.putUserPolicy(selectedUser, selectedPolicy, policy, originalPolicy, activeProfileId);
      const saved = JSON.stringify(JSON.parse(policy));
      setOriginalPolicy(saved);
      setPolicy(readablePolicy(saved));
      toast.success(`Saved policy ${selectedPolicy}`);
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  };

  if (!activeProfileId || !activeProfile) {
    return <Box sx={{ p: 4 }}><Alert severity="info">Select a Ceph RGW profile to manage users.</Alert></Box>;
  }

  if (!canManageUsers) {
    return <Box sx={{ p: 4 }}><Alert severity="info">User management is disabled for this profile. Enable “Ceph RGW global administrator” in the profile settings to use it.</Alert></Box>;
  }

  return (
    <Box sx={{ p: 3, height: '100%', minHeight: 0, display: 'flex', flexDirection: 'column', gap: 2 }}>
      <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 2 }}>
        <Box>
          <Typography variant="h4">Users</Typography>
          <Typography variant="body2" color="text.secondary">
            {activeProfile.name} · Ceph RGW users and inline policies
          </Typography>
        </Box>
        <Button startIcon={<RefreshIcon />} onClick={() => void loadUsers()} disabled={loadingUsers || saving}>
          Refresh
        </Button>
      </Box>

      {error && <Alert severity="error" onClose={() => setError('')}>{error}</Alert>}
      <Alert severity="info">
        Users are listed cluster-wide through Ceph Admin Ops. Existing inline policies are read and saved through Ceph&apos;s IAM-compatible policy API.
      </Alert>

      <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', md: '240px 240px minmax(360px, 1fr)' }, gridTemplateRows: { md: 'minmax(0, 1fr)' }, gap: 2, flex: 1, minHeight: 0, overflow: { xs: 'auto', md: 'hidden' } }}>
        <Paper variant="outlined" sx={{ minHeight: { xs: 180, md: 0 }, height: { md: '100%' }, overflow: 'auto' }}>
          <Typography variant="subtitle2" sx={{ px: 2, py: 1.5 }}>Users ({users.length})</Typography>
          <Divider />
          {loadingUsers ? <Box sx={{ p: 3, textAlign: 'center' }}><CircularProgress size={24} /></Box> : (
            <List dense disablePadding>
              {users.map(user => (
                <ListItemButton key={user} selected={selectedUser === user} onClick={() => void selectUser(user)}>
                  <ListItemText primary={user} primaryTypographyProps={{ noWrap: true, title: user }} />
                </ListItemButton>
              ))}
              {!users.length && <Typography variant="body2" color="text.secondary" sx={{ p: 2 }}>No users found.</Typography>}
            </List>
          )}
        </Paper>

        <Paper variant="outlined" sx={{ minHeight: { xs: 180, md: 0 }, height: { md: '100%' }, overflow: 'auto' }}>
          <Typography variant="subtitle2" sx={{ px: 2, py: 1.5 }}>Inline policies ({policies.length})</Typography>
          <Divider />
          {loadingPolicies ? <Box sx={{ p: 3, textAlign: 'center' }}><CircularProgress size={24} /></Box> : (
            <List dense disablePadding>
              {policies.map(name => (
                <ListItemButton key={name} selected={selectedPolicy === name} onClick={() => void selectPolicy(name)}>
                  <ListItemText primary={name} primaryTypographyProps={{ noWrap: true, title: name }} />
                </ListItemButton>
              ))}
              {!selectedUser && <Typography variant="body2" color="text.secondary" sx={{ p: 2 }}>Select a user.</Typography>}
              {selectedUser && !policies.length && !loadingPolicies && <Typography variant="body2" color="text.secondary" sx={{ p: 2 }}>No inline policies.</Typography>}
            </List>
          )}
        </Paper>

        <Paper variant="outlined" sx={{ p: 2, minHeight: { xs: 320, md: 0 }, height: { md: '100%' }, display: 'flex', flexDirection: 'column', gap: 1.5, overflow: 'hidden' }}>
          <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 2 }}>
            <Box sx={{ minWidth: 0 }}>
              <Typography variant="subtitle1" noWrap>{selectedPolicy || 'Policy JSON'}</Typography>
              {selectedUser && <Typography variant="caption" color="text.secondary" noWrap>{selectedUser}</Typography>}
            </Box>
            <Button variant="contained" startIcon={<SaveIcon />} onClick={() => void savePolicy()} disabled={!selectedPolicy || loadingPolicy || saving || policy === readablePolicy(originalPolicy)}>
              {saving ? 'Saving...' : 'Save'}
            </Button>
          </Box>
          {loadingPolicy ? <Box sx={{ flex: 1, display: 'grid', placeItems: 'center' }}><CircularProgress size={28} /></Box> : (
            <TextField
              fullWidth
              multiline
              rows={14}
              value={policy}
              onChange={event => setPolicy(event.target.value)}
              disabled={!selectedPolicy || saving}
              placeholder="Select an inline policy to view its JSON document."
              inputProps={{ spellCheck: false, style: { fontFamily: 'monospace', fontSize: 13 } }}
              sx={{
                flex: 1,
                minHeight: 0,
                '& .MuiInputBase-root': { height: '100%', alignItems: 'stretch', overflow: 'hidden' },
                '& .MuiInputBase-inputMultiline': {
                  height: '100% !important',
                  overflow: 'auto !important',
                  boxSizing: 'border-box',
                  overscrollBehavior: 'contain',
                },
              }}
            />
          )}
        </Paper>
      </Box>
    </Box>
  );
}
