// The question before "Prepare 3D data" for every installed model: how many
// models, how many maps and about how long, with the models in use (usually
// what's wanted) one click away.

import { useEffect, useState } from 'react';
import { allModelsPlan, prepareInBackground, type AllModelsPlan, type PrepareRequest } from '../prepare';
import { errText } from '../text';
import { plural } from '../undo';
import { aboutTime } from '../video3d';
import { Modal } from './Dialogs';

export function PrepareAllDialog(props: {
  request: PrepareRequest;
  onClose: () => void;
  onStarted: (r: 'started' | 'queued' | 'already', inUse: boolean) => void;
}) {
  const [plan, setPlan] = useState<AllModelsPlan | null>(null);
  const [err, setErr] = useState('');
  const { request } = props;
  useEffect(() => {
    let alive = true;
    allModelsPlan(request).then((p) => alive && setPlan(p)).catch((e) => alive && setErr(errText(e)));
    return () => {
      alive = false;
    };
  }, [request]);
  const start = (inUse: boolean) => {
    props.onClose();
    props.onStarted(prepareInBackground({ ...request, inUse }), inUse);
  };
  const nothing = !!plan && (plan.maps === 0 || !plan.models.length);
  return (
    <Modal title="Prepare 3D data for every installed model?" onClose={props.onClose}>
      <div className="muted" style={{ fontSize: 14, lineHeight: 1.6 }}>
        {!plan && !err && 'Counting…'}
        {err && `It couldn't be counted: ${err}`}
        {plan && !plan.models.length && 'No depth or outline model is installed, so there is nothing to work out.'}
        {plan && plan.models.length > 0 && plan.maps === 0 && `Every picture in ${request.what} already has its maps for every installed model.`}
        {plan && !nothing && (
          <>
            <div>{plural(plan.maps, 'map')} for {plural(plan.pictures, 'picture')} and {plural(plan.models.length, 'model')} ({plan.models.join(', ')}): <b>{aboutTime(plan.seconds)}</b>{plan.measured ? '' : ' (a rough guess: not all of them have run on this computer yet)'}.</div>
            <div style={{ marginTop: 6 }}>The viewer only uses the models chosen in the 3D settings. The others are only worth it if you often switch between models.</div>
          </>
        )}
      </div>
      <div className="row" style={{ justifyContent: 'flex-end', flexWrap: 'wrap' }}>
        <button type="button" className="btn" onClick={props.onClose}>Cancel</button>
        <button type="button" className="btn" disabled={nothing || (!plan && !err)} onClick={() => start(false)}>Every installed model</button>
        <button type="button" className="btn btn-primary" autoFocus onClick={() => start(true)}>Only the models in use</button>
      </div>
    </Modal>
  );
}
