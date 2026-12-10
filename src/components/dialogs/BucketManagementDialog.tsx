'use client';

import { useEffect, useRef, useState } from 'react';
import { Alert, Box, Button, Dialog, DialogActions, DialogContent, DialogTitle, IconButton, TextField, Typography } from '@mui/material';
import AddIcon from '@mui/icons-material/Add';
import DeleteIcon from '@mui/icons-material/DeleteOutline';
import { bucketApi, type BucketTag } from '@/lib/tauri';
import { toast } from '@/store/toastStore';

export interface BucketAction {
  mode: 'create' | 'delete' | 'policy' | 'tags';
  profileId: string;
  region: string;
  bucket?: string;
}

// Pretty-print a policy document for editing; fall back to the raw text when
// it cannot be parsed so the value stays visible and editable.
function formatPolicyJson(value: string): string {
  try {
    return JSON.stringify(JSON.parse(value), null, 2);
  } catch {
    return value;
  }
}

export default function BucketManagementDialog({ action, onClose }: { action: BucketAction; onClose: () => void }) {
  const [name, setName] = useState(action.bucket || '');
  const [region, setRegion] = useState(action.region);
  const [confirmation, setConfirmation] = useState('');
  const [policy, setPolicy] = useState('');
  const [originalPolicy, setOriginalPolicy] = useState<string | null>(null);
  const [tags, setTags] = useState<BucketTag[]>([]);
  const [originalTags, setOriginalTags] = useState<BucketTag[] | null>(null);
  const [loaded, setLoaded] = useState(action.mode !== 'policy' && action.mode !== 'tags');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const submitting = useRef(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    let cancelled = false;
    if (action.mode === 'policy' && action.bucket) {
      bucketApi.getBucketPolicy(action.bucket, action.region, action.profileId).then(value => {
        if (cancelled) return;
        setOriginalPolicy(value);
        setPolicy(value ? formatPolicyJson(value) : '');
        setLoaded(true);
      }).catch(error => {
        if (!cancelled) setError(String(error));
      });
    } else if (action.mode === 'tags' && action.bucket) {
      bucketApi.getBucketTags(action.bucket, action.region, action.profileId).then(value => {
        if (cancelled) return;
        setOriginalTags(value);
        setTags(value);
        setLoaded(true);
      }).catch(error => {
        if (!cancelled) setError(String(error));
      });
    }
    return () => { cancelled = true; mounted.current = false; };
  }, [action]);

  const submit = async () => {
    if (submitting.current || !loaded) return;
    if (action.mode !== 'create' && action.mode !== 'tags' && confirmation !== action.bucket) return;
    if (action.mode === 'policy' && policy.trim()) {
      try {
        const value = JSON.parse(policy);
        if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error();
      } catch {
        setError('Enter a valid JSON policy object.');
        return;
      }
    }
    submitting.current = true;
    setBusy(true);
    setError('');
    try {
      if (action.mode === 'create') {
        await bucketApi.createBucket(name.trim(), region.trim(), action.profileId);
        toast.success(`Created bucket ${name.trim()}`);
      } else if (action.mode === 'delete') {
        await bucketApi.deleteBucket(action.bucket!, action.region, confirmation, action.profileId);
        toast.success(`Deleted bucket ${action.bucket}`);
      } else if (action.mode === 'policy') {
        await bucketApi.putBucketPolicy(action.bucket!, action.region, policy.trim() ? policy : null, originalPolicy, action.profileId);
        toast.success(policy.trim() ? 'Bucket policy saved' : 'Bucket policy removed');
      } else {
        await bucketApi.putBucketTags(action.bucket!, action.region, tags, originalTags || [], action.profileId);
        toast.success(tags.length ? 'Bucket tags saved' : 'Bucket tags removed');
      }
      if (mounted.current) onClose();
    } catch (error) {
      if (mounted.current) setError(error instanceof Error ? error.message : String(error));
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  const title = action.mode === 'create' ? 'Create bucket'
    : action.mode === 'delete' ? 'Delete bucket'
    : action.mode === 'policy' ? 'Bucket policy'
    : 'Bucket tags';
  const submitLabel = action.mode === 'create' ? 'Create'
    : action.mode === 'delete' ? 'Delete'
    : action.mode === 'policy' ? (policy.trim() ? 'Save policy' : 'Remove policy')
    : (tags.length ? 'Save tags' : 'Remove all tags');

  const tagKeys = tags.map(tag => tag.key.trim());
  const tagsInvalid = tags.some(tag => !tag.key.trim())
    || tagKeys.some((key, index) => key && tagKeys.indexOf(key) !== index)
    || tagKeys.filter(Boolean).length > 10;

  const updateTag = (index: number, patch: Partial<BucketTag>) => {
    setTags(current => current.map((tag, i) => i === index ? { ...tag, ...patch } : tag));
  };

  return (
    <Dialog open onClose={busy ? undefined : onClose} fullWidth maxWidth={action.mode === 'policy' ? 'md' : (action.mode === 'tags' ? 'sm' : 'sm')} aria-labelledby="bucket-action-title">
      <DialogTitle id="bucket-action-title">{title}</DialogTitle>
      <DialogContent>
        {error && <Alert severity="error" sx={{ mb: 2 }}>{error}</Alert>}
        {action.mode === 'create' ? <>
          <TextField autoFocus fullWidth margin="dense" label="Bucket name" value={name} disabled={busy} onChange={event => setName(event.target.value)} helperText="Use 3 to 63 lowercase letters, numbers, dots or hyphens." />
          <TextField fullWidth margin="dense" label="Region" value={region} disabled={busy} onChange={event => setRegion(event.target.value)} />
          <Typography variant="body2" color="text.secondary" sx={{ mt: 2 }}>The bucket is created with your provider&apos;s default access settings. Some providers require bucket creation through their own console.</Typography>
        </> : <>
          <Typography sx={{ mb: 2, overflowWrap: 'anywhere' }}>{action.bucket}</Typography>
          {action.mode === 'delete' && <Alert severity="warning" sx={{ mb: 2 }}>Only empty buckets can be deleted. Remove all objects, versions and delete markers first. Deletion cannot be undone.</Alert>}
          {action.mode === 'policy' && <>
            <Typography variant="body2" color="text.secondary" sx={{ mb: 1 }}>Changing a policy changes access to this bucket. Clear the policy field to remove the current policy. Avoid editing it elsewhere while saving; your provider cannot atomically reject simultaneous policy changes.</Typography>
            <TextField fullWidth multiline minRows={10} maxRows={20} label="Policy JSON" value={policy} disabled={!loaded || busy} onChange={event => setPolicy(event.target.value)} sx={{ mb: 2, '& textarea': { fontFamily: 'monospace', fontSize: '0.875rem' } }} />
            {!loaded && !error && <Typography role="status">Loading policy...</Typography>}
          </>}
          {action.mode === 'tags' && <>
            <Typography variant="body2" color="text.secondary" sx={{ mb: 1 }}>Up to 10 tags with unique keys of 1 to 128 characters and values of at most 256 characters. Save an empty list to remove every tag.</Typography>
            {tags.map((tag, index) => (
              <Box key={index} sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
                <TextField
                  fullWidth
                  size="small"
                  margin="dense"
                  placeholder="Key"
                  value={tag.key}
                  disabled={!loaded || busy}
                  onChange={event => updateTag(index, { key: event.target.value })}
                  slotProps={{ htmlInput: { 'aria-label': `Tag key ${index + 1}` } }}
                />
                <TextField
                  fullWidth
                  size="small"
                  margin="dense"
                  placeholder="Value"
                  value={tag.value}
                  disabled={!loaded || busy}
                  onChange={event => updateTag(index, { value: event.target.value })}
                  slotProps={{ htmlInput: { 'aria-label': `Tag value ${index + 1}` } }}
                />
                <IconButton size="small" aria-label={`Remove tag ${index + 1}`} disabled={!loaded || busy} onClick={() => setTags(current => current.filter((_, i) => i !== index))}>
                  <DeleteIcon fontSize="small" />
                </IconButton>
              </Box>
            ))}
            <Button
              size="small"
              startIcon={<AddIcon />}
              disabled={!loaded || busy || tags.length >= 10}
              onClick={() => setTags(current => [...current, { key: '', value: '' }])}
              sx={{ mt: 0.5 }}
            >
              Add tag
            </Button>
            {!loaded && !error && <Typography role="status" sx={{ mt: 1 }}>Loading tags...</Typography>}
            {tagsInvalid && <Alert severity="warning" sx={{ mt: 2 }}>Tag keys must be unique, non-empty, and limited to 10 tags.</Alert>}
          </>}
          {action.mode !== 'tags' && <TextField fullWidth margin="dense" label="Type the bucket name to confirm" value={confirmation} disabled={busy} onChange={event => setConfirmation(event.target.value)} />}
        </>}
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose} disabled={busy}>Cancel</Button>
        <Button
          variant="contained"
          color={action.mode === 'delete' ? 'error' : 'primary'}
          onClick={submit}
          disabled={busy || !loaded || (action.mode === 'tags' ? tagsInvalid : confirmation !== action.bucket)}
        >
          {busy ? 'Working...' : submitLabel}
        </Button>
      </DialogActions>
    </Dialog>
  );
}
