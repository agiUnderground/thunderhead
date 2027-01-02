// Pointer input pushed from the session view over a channel instead of one
// HTTP request per event (mouse-move?x=&y=):
//  - the WebRTC "input" data channel (reliable, ordered, on the same peer
//    connection as the video) when WebRTC is up;
//  - else the /ws/input WebSocket (always available);
//  - `send` returns false when neither is open, so the caller falls back to
//    the HTTP endpoints (the old way, kept as the last resort).
//
// Both carriers carry the same 5-byte binary frame (see backend input.rs):
//   [0] kind   [1..3] a: i16 LE   [3..5] b: i16 LE
//   0 move (x, y) · 1 button down (b) · 2 button up (b) · 3 wheel (dx, dy)

export type InputEvent =
  | { t: 'move'; x: number; y: number }
  | { t: 'down'; b: number }
  | { t: 'up'; b: number }
  | { t: 'wheel'; dx: number; dy: number };

const clampI16 = (v: number): number => Math.max(-32768, Math.min(32767, Math.round(v)));

export function encodeInputEvent(e: InputEvent): ArrayBuffer {
  const buf = new ArrayBuffer(5);
  const dv = new DataView(buf);
  switch (e.t) {
    case 'move':
      dv.setUint8(0, 0);
      dv.setInt16(1, clampI16(e.x), true);
      dv.setInt16(3, clampI16(e.y), true);
      break;
    case 'down':
      dv.setUint8(0, 1);
      dv.setInt16(1, clampI16(e.b), true);
      break;
    case 'up':
      dv.setUint8(0, 2);
      dv.setInt16(1, clampI16(e.b), true);
      break;
    case 'wheel':
      dv.setUint8(0, 3);
      dv.setInt16(1, clampI16(e.dx), true);
      dv.setInt16(3, clampI16(e.dy), true);
      break;
  }
  return buf;
}

export interface InputSender {
  /** True when the event went out on the data channel or the WebSocket. */
  send(e: InputEvent): boolean;
  close(): void;
}

export interface InputSenderOptions {
  /** ws://host/ws/input of the session. */
  wsUrl: string;
  /** The session's WebRTC "input" data channel (null until it exists). */
  getDataChannel: () => RTCDataChannel | null;
  /** Reconnect delay for the WebSocket (ms). */
  retryMs?: number;
}

/** Creates the input sender and opens the /ws/input fallback connection. */
export function createInputSender(opts: InputSenderOptions): InputSender {
  const retryMs = opts.retryMs ?? 2000;
  let ws: WebSocket | null = null;
  let closed = false;
  let retry: ReturnType<typeof setTimeout> | undefined;

  const connect = () => {
    if (closed || ws) return;
    try {
      const s = new WebSocket(opts.wsUrl);
      s.binaryType = 'arraybuffer';
      s.onclose = () => {
        if (ws !== s) return;
        ws = null;
        if (!closed) retry = setTimeout(connect, retryMs);
      };
      s.onerror = () => {
        try {
          s.close();
        } catch {
          /* already closed */
        }
      };
      ws = s;
    } catch {
      /* no WebSocket here: the HTTP endpoints remain the fallback */
    }
  };
  connect();

  return {
    send(e) {
      const dc = opts.getDataChannel();
      if (dc && dc.readyState === 'open') {
        try {
          dc.send(encodeInputEvent(e));
          return true;
        } catch {
          /* fall through to the WebSocket */
        }
      }
      if (ws && ws.readyState === WebSocket.OPEN) {
        try {
          ws.send(encodeInputEvent(e));
          return true;
        } catch {
          /* fall through to the HTTP fallback */
        }
      }
      connect(); // (re)try for the next event
      return false;
    },
    close() {
      closed = true;
      if (retry !== undefined) clearTimeout(retry);
      if (ws) {
        const s = ws;
        ws = null;
        try {
          s.close();
        } catch {
          /* already closed */
        }
      }
    },
  };
}
