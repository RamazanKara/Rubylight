// Play derives a pairing secret. A browser visit signs the host's challenge.
// Only the uncompressed public point ever leaves WebCrypto.
export function hexBytesOf(buffer: ArrayBuffer): string {
  return [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

export async function browserKey(subtle: SubtleCrypto, name: 'ECDH' | 'ECDSA') {
  const keys = await subtle.generateKey({ name, namedCurve: 'P-256' }, false, [name === 'ECDH' ? 'deriveBits' : 'sign']);
  const raw = await subtle.exportKey('raw', keys.publicKey);
  if (raw.byteLength !== 65 || keys.privateKey.extractable) throw new Error();
  return { privateKey: keys.privateKey, publicKeyHex: hexBytesOf(raw) };
}
