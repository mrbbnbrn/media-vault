// "Show which": the files of a phone transfer that didn't make it, and why.
// Mounted once by App; transfer.ts says when.

import { showFailures, useFailures } from '../transfer';
import { Modal } from './Dialogs';
import '../phonetransfer.css';

/** More than this many aren't listed one by one. */
const MOST = 500;

export function TransferFailures() {
  const f = useFailures();
  if (!f) return null;
  const close = () => showFailures(null);
  return (
    <Modal title={f.title} onClose={close}>
      <ul className="pt-fails">
        {f.files.slice(0, MOST).map(([name, why], i) => (
          <li key={i}><b>{name || 'A file'}</b><span className="faint">{why}</span></li>
        ))}
        {f.files.length > MOST && <li className="faint">…and {(f.files.length - MOST).toLocaleString('en-US')} more</li>}
      </ul>
      <div className="row" style={{ justifyContent: 'flex-end' }}>
        <button type="button" className="btn btn-primary" onClick={close}>Close</button>
      </div>
    </Modal>
  );
}
