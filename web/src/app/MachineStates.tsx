'use client';

import { useEffect, useState, type SyntheticEvent } from 'react';
import {
  listMachineStates, loadMachineState, saveMachineState,
  type MachineLifecycle, type SavedState,
} from '@/lib/api';

interface Props {
  lifecycle: MachineLifecycle | undefined;
  onLoaded: () => void | Promise<void>;
}

function errorText(error: unknown) {
  return error instanceof Error ? error.message : 'Machine state operation failed.';
}

async function readCatalog() {
  const result = await listMachineStates();
  if (!result.success || !result.data) throw new Error(result.error ?? 'Could not list saved states.');
  return result.data;
}

const button = 'rounded-lg border border-zinc-700 bg-zinc-800 px-3 py-2 text-sm font-medium hover:bg-zinc-700 disabled:opacity-50';

export default function MachineStates({ lifecycle, onLoaded }: Props) {
  const [name, setName] = useState('');
  const [states, setStates] = useState<SavedState[]>([]);
  const [busy, setBusy] = useState<string | null>('Reading saved states…');
  const [message, setMessage] = useState('');
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    readCatalog()
      .then(items => { if (active) setStates(items); })
      .catch((cause: unknown) => { if (active) setError(errorText(cause)); })
      .finally(() => { if (active) setBusy(null); });
    return () => { active = false; };
  }, []);

  async function run(label: string, operation: () => Promise<void>) {
    setError('');
    setMessage('');
    setBusy(label);
    try {
      await operation();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  function save(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const overwrite = states.some(item => item.name === name);
    if (overwrite && !window.confirm(`Replace the saved state “${name}”? This cannot be undone.`)) return;
    void run('Saving…', async () => {
      const result = await saveMachineState({ name, overwrite });
      if (!result.success) throw new Error(result.error ?? 'Save failed.');
      setMessage(`Saved “${name}” on the host.`);
      setName('');
      setStates(await readCatalog());
    });
  }

  function load(slot: string) {
    if (lifecycle !== 'Stopped' && !window.confirm(
      `Load “${slot}” and replace the current session? Unsaved progress and queued commands will be lost. The restored machine will be paused.`,
    )) return;
    void run('Loading…', async () => {
      const result = await loadMachineState({ name: slot });
      if (!result.success) throw new Error(result.error ?? 'Load failed.');
      setMessage(`Loaded “${slot}”. Resume when ready.`);
      await onLoaded();
    });
  }

  const canSave = lifecycle === 'Running' || lifecycle === 'Suspended';
  return (
    <section aria-label="Machine states" className="space-y-3 rounded-2xl border border-zinc-800 bg-zinc-900/60 p-4">
      <div className="flex items-center justify-between gap-2">
        <h2 className="font-semibold">Machine states</h2>
        <button type="button" className={button} disabled={!!busy}
          onClick={() => run('Refreshing…', async () => { setStates(await readCatalog()); })}>
          Refresh
        </button>
      </div>
      <p className="text-xs leading-relaxed text-zinc-400">
        Private host files include RAM, ROM and disks. Loading pauses the machine.
        Save again to keep changes to embedded disks.
      </p>
      <form className="flex gap-2" onSubmit={save}>
        <input aria-label="State name" required maxLength={64} pattern="[A-Za-z0-9][A-Za-z0-9_\-]{0,63}"
          title="Start with a letter or digit. Use letters A–Z, digits, hyphens and underscores."
          value={name} onChange={event => { setName(event.target.value); }} disabled={!!busy || !canSave}
          placeholder={canSave ? 'State name' : 'Start or load to save'}
          className="min-w-0 flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm focus:border-amber-400" />
        <button type="submit" disabled={!canSave || !!busy || !name}
          className="rounded-lg bg-amber-400 px-4 py-2 text-sm font-semibold text-zinc-950 hover:bg-amber-300 disabled:opacity-50">
          Save
        </button>
      </form>
      {error && <p role="alert" className="break-words text-sm text-red-300">{error}</p>}
      <p role="status" className="break-words text-sm text-amber-300">{busy ?? message}</p>
      {states.length > 0 ? (
        <ul className="max-h-60 divide-y divide-zinc-800 overflow-y-auto">
          {states.map(item => (
            <li key={item.name} className="flex items-center justify-between gap-3 py-2">
              <div className="min-w-0">
                <p className="break-all text-sm font-medium">{item.name}</p>
                <p className="text-xs text-zinc-400">
                  {new Date(item.modified_unix_ms).toLocaleString()} · {(item.size / 1048576).toFixed(1)} MiB
                </p>
              </div>
              <button type="button" aria-label={`Load ${item.name}`} className={button}
                disabled={!lifecycle || !!busy} onClick={() => { load(item.name); }}>Load</button>
            </li>
          ))}
        </ul>
      ) : !busy && !error && <p className="text-sm text-zinc-400">No saved states yet.</p>}
    </section>
  );
}
