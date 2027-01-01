/**
 * Why the desktop is gone, in the page's words: a title, what happened and what to do next.
 *
 * `describeWorkEnding` names the case. What the host itself said replaces the sentence here, so an
 * owner's reason always reaches the person. An action the host has not confirmed never reads as done.
 */
import { linuxHost } from '../lib/platform';
import { describeWorkEnding, type WorkEnding } from '../lib/webrtc/work';

export interface EndingWords {
  title: string;
  what: string;
  next: string;
}

const LOOK = 'On the PC, open Rubylight and look at Second desktop to see whether it happened.';
const NEW_CODE = 'To come back, ask for a new code.';
const WORDS: Readonly<Record<string, EndingWords>> = {
  disconnected: { title: 'You’re disconnected', what: 'Your apps keep running on the PC.', next: NEW_CODE },
  'workstation-ended': { title: 'The private desktop ended', what: linuxHost ? 'The private desktop and its apps are closed.' : 'It was signed out and its apps are closed.', next: 'To start again, ask for a new code.' },
  'workstation-restarting': { title: 'The private desktop is restarting', what: 'The PC itself keeps running.', next: 'Give it a moment, then come back with a new code.' },
  'expired-grant': { title: 'Your time is up', what: 'The code was good for a limited time. Your apps keep running on the PC.', next: NEW_CODE },
  'approval-declined': { title: 'Not allowed', what: 'Someone at the PC said no.', next: 'Talk to the PC’s owner before you try again.' },
  'approval-expired': { title: 'Nobody answered', what: 'The question at the PC timed out.', next: 'Make sure someone is there, then try again with a new code.' },
  'stale-generation': { title: 'This code is out of date', what: 'The private desktop was restarted since the code was made.', next: 'Ask for a new code.' },
  'wan-denied': { title: 'Only at home', what: 'This code does not work over the internet.', next: 'Connect in the PC’s network, or ask its owner to allow internet access.' },
  'isolation-lost': { title: 'Stopped to be safe', what: 'The PC could not keep the private desktop separate, so picture and input stopped.', next: 'On the PC, open Rubylight and look at Second desktop.' },
  'handoff-replaced': { title: 'Another device took over', what: 'The private desktop is now controlled from there.', next: 'To take it back, come back with a new code.' },
  revoked: { title: 'Access was removed', what: 'The PC’s owner ended your access.', next: 'Ask the owner if you still need it.' },
  'end-unconfirmed': { title: 'Not confirmed yet', what: 'You asked to end the second desktop. This browser disconnected, but the PC has not answered.', next: LOOK },
  'restart-unconfirmed': { title: 'Not confirmed yet', what: 'You asked to restart the second desktop. This browser disconnected, but the PC has not answered.', next: LOOK },
  'handoff-unconfirmed': { title: 'Not confirmed yet', what: 'You handed off control. This browser disconnected, but the PC has not answered.', next: LOOK },
  'unconfirmed-action': { title: 'Not confirmed yet', what: 'This browser disconnected, but the PC has not answered.', next: LOOK },
};
const LOST: EndingWords = { title: 'Connection lost', what: 'Your apps keep running on the PC.', next: 'Check your network, then come back with a new code.' };

export function endingWords(ending: WorkEnding): EndingWords {
  const code = ending.code === 'invalid-generation' ? 'stale-generation' : ending.code;
  const words = WORDS[code] ?? (ending.unconfirmed ? WORDS['unconfirmed-action'] : undefined) ?? LOST;
  const said = ending.message.trim();
  return said && said !== describeWorkEnding(ending.code).message ? { ...words, what: said } : words;
}
