// Everything the window says about the library not being saved: the red bar
// while it doesn't work, the question before locking or closing would lose
// changes, and what was lost. Also the offer for files no item points to.

import { useEffect, useRef, useState } from 'react';
import { api, onEvent, type AppState, type SaveTrouble, type Strays, type Unsaved } from '../api';
import { lockVault, setUnsavedAsker, straysText, troubleText, unsavedText } from '../locking';
import { say } from '../messages';
import { errText } from '../text';
import { ConfirmDialog, Modal } from './Dialogs';
import { WarnIcon } from './Icons';
import { MissingFromCopy } from './SecondCopy';

/** Once, in App: the bar (while the vault is open) and the questions. */
export function SaveGuard({ app, refresh }: { app: AppState; refresh: () => Promise<unknown> }) {
  const [trouble, setTrouble] = useState<SaveTrouble | null>(app.saveTrouble ?? null);
  const [lockWhy, setLockWhy] = useState<string | null>(null);
  const [without, setWithout] = useState(false);
  const [closeWhy, setCloseWhy] = useState<string | null>(null);
  const [strays, setStrays] = useState<Strays | null>(null);
  const open = !!app.session && !app.session.needsNewPassword;
  const reload = useRef(refresh);
  reload.current = refresh;

  useEffect(() => setTrouble(app.saveTrouble ?? null), [app.saveTrouble]);
  useEffect(() => {
    if (!app.session) {
      setTrouble(null);
      setLockWhy(null);
      setWithout(false);
      setStrays(null);
    }
  }, [app.session]);
  useEffect(() => {
    setUnsavedAsker(setLockWhy);
    const offs = [
      onEvent<SaveTrouble | null>('save-state', setTrouble),
      onEvent<string>('close-asks', (why) => {
        setCloseWhy(why);
        // (Until this arrives the close button closes at once: the window may not work.)
        api.closeQuestionShown().catch(() => {});
      }),
      onEvent<Unsaved>('vault-unsaved', () => void reload.current().catch(() => {})),
      onEvent<Strays>('strays-found', setStrays),
    ];
    return () => {
      setUnsavedAsker(null);
      offs.forEach((o) => o.then((u) => u()));
    };
  }, []);

  const tryAgain = () => api.saveNow().then(() => {
    setTrouble(null);
    say('Everything is saved.', 'done');
  }, (e) => say(errText(e), 'problem'));

  return (
    <>
      {open && trouble && (
        <div className="error row-between savebar" role="alert">
          <span className="row" style={{ gap: 10, alignItems: 'flex-start' }}><WarnIcon size={18} /> <span><b>Not saved.</b> {troubleText(trouble)}</span></span>
          <span className="row" style={{ gap: 8, flexShrink: 0 }}>
            {trouble.ask && <button type="button" className="btn btn-sm" onClick={() => setWithout(true)}>Go on without it…</button>}
            <button type="button" className="btn btn-sm" onClick={() => void tryAgain()}>{trouble.ask ? 'Try again' : 'Save now'}</button>
          </span>
        </div>
      )}
      {open && without && (
        <ConfirmDialog title="Save without keeping the old library?" confirm="Save without it" danger cancel="Not now" onClose={() => setWithout(false)}
          onConfirm={() => void api.saveWithoutWayBack().then(() => {
            setTrouble(null);
            say('Everything is saved.', 'done');
          }, (e) => say(errText(e), 'problem'))}>
          This version keeps the library in a new form that older builds can’t open. Without the old one there is no way back to them for this
          vault. Nothing else is lost: your folders, tags, pictures and videos all stay.
        </ConfirmDialog>
      )}
      {lockWhy && (
        <ConfirmDialog title="The last changes can't be saved" confirm="Lock anyway" danger cancel="Stay open"
          onClose={() => setLockWhy(null)} onConfirm={() => lockVault(true)}>
          {lockWhy} Locking now loses what you changed since the last save. Your pictures and videos themselves are safe in the vault.
        </ConfirmDialog>
      )}
      {closeWhy && (
        <Modal title="The last changes can't be saved" onClose={() => {
          setCloseWhy(null);
          api.closeAnswer(false).catch(() => {});
        }}>
          <div className="muted" style={{ fontSize: 14, lineHeight: 1.6 }}>
            {closeWhy} Closing now loses what you changed since the last save. Your pictures and videos themselves are safe in the vault.
          </div>
          <div className="row" style={{ justifyContent: 'flex-end' }}>
            <button type="button" className="btn btn-danger-solid" onClick={() => api.closeAnswer(true).catch(() => {})}>Close anyway</button>
            <button type="button" className="btn btn-primary" data-autofocus onClick={() => {
              setCloseWhy(null);
              api.closeAnswer(false).catch(() => {});
            }}>Keep it open</button>
          </div>
        </Modal>
      )}
      {open && strays && <StraysDialog found={strays} onClose={() => setStrays(null)} />}
    </>
  );
}

/** After a crash or an older library: what to do with files no item points to. Nothing is ever deleted here. */
export function StraysDialog({ found, onClose }: { found: Strays; onClose: () => void }) {
  const run = async (task: 'recover' | 'missingToTrash') => {
    try {
      await api.storageTask(task);
      onClose();
    } catch (e) {
      say(errText(e), 'problem');
    }
  };
  return (
    <Modal title={found.count > 0 ? 'Files without a place in the library' : 'Items without their file'} onClose={onClose}>
      <div className="muted" style={{ fontSize: 14, lineHeight: 1.6 }}>
        <p style={{ margin: 0 }}>{straysText(found)}</p>
        {found.count > 0 && (
          <p style={{ margin: '10px 0 0' }}>
            They came in after the library was last saved, or after the library backup that is used now; some may be files you deleted for
            good whose space wasn't given back yet. “Put them in a folder”
            makes a folder “Recovered” with all of them. “Leave them” changes nothing: they stay in the vault, and Settings → Free up space still offers it.
          </p>
        )}
        {found.missing > 0 && (
          <p style={{ margin: '10px 0 0' }}>They were deleted for good after that library was saved, or one of the vault’s files was lost. Moved to the trash, they no longer stand in the way of giving back unused space.</p>
        )}
        {found.missing > 0 && <MissingFromCopy onDone={onClose} />}
      </div>
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn" onClick={() => {
          api.straysLeave().catch(() => {});
          onClose();
        }}>Leave them</button>
        {found.missing > 0 && <button type="button" className="btn" onClick={() => void run('missingToTrash')}>Move the empty items to the trash</button>}
        {found.count > 0 && <button type="button" className="btn btn-primary" data-autofocus onClick={() => void run('recover')}>Put them in a folder</button>}
      </div>
    </Modal>
  );
}

/** The start screen: the last changes of a vault were lost (until "OK"). */
export function UnsavedNotice({ unsaved, onSeen }: { unsaved: Unsaved; onSeen: () => void }) {
  return (
    <div className="error row-between" role="alert" style={{ margin: '0 24px 12px' }}>
      <span>{unsavedText(unsaved)}</span>
      <button type="button" className="btn btn-sm" onClick={() => void api.unsavedSeen().then(onSeen, () => {})}>OK</button>
    </div>
  );
}
