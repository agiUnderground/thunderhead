import React, { useState, useEffect, useRef, useCallback } from 'react';
import { CONFIG } from '../config';
import { isEngineView, isShowProbedPixels, sessionFrameEndpoint, sessionFrameIntervalMs, subscribeEngineView } from '../engineView';
import { createSessionRecorder, formatRecordingTime } from '../recording';
import type { RecordingInfo, RecordingUpload } from '../api';
import type { SessionRecorder } from '../recording';
import { nextEma, type StreamTransport } from '../streamTransport';
import { createInputSender, type InputEvent, type InputSender } from '../inputChannel';
import './SessionContainer.css';

interface Session {
  id: string;
  ip: string;
  name: string;
  selected: boolean;
  userAssistSelected: boolean;
  maximized: boolean;
  screenshot?: string;
  isConnected: boolean;
  ws?: WebSocket;
  videoInterval?: number;
  pingInterval?: number;
}

interface Task {
  id: string;
  status: string;
  message: string;
  sessionId?: string;
  sequenceNumber?: number;
  createdAt?: number;
  completedAt?: number; // Store when task was completed or cancelled
  timerInterval?: number;
  isPlaceholder?: boolean; // Flag to identify placeholder tasks
  originalMessage?: string; // Store original message to match with backend response
}

type FrameSurface = HTMLImageElement | HTMLCanvasElement;

type CursorButton = 'left' | 'right';

type CursorCommand =
  | { kind: 'press'; x: number; y: number; button: CursorButton }
  | { kind: 'release'; x?: number; y?: number; button: CursorButton };

// Natural (screen) size of the element showing the session: the image in
// full-screenshot mode, the canvas in delta mode.
const surfaceSize = (el: FrameSurface) =>
  el instanceof HTMLCanvasElement
    ? { width: el.width, height: el.height }
    : { width: el.naturalWidth || el.width, height: el.naturalHeight || el.height };

// A point of the image in the session's screen pixels (the image is scaled).
const sessionPoint = (el: FrameSurface, clientX: number, clientY: number) => {
  const r = el.getBoundingClientRect();
  const { width, height } = surfaceSize(el);
  if (!width || !height || r.width === 0 || r.height === 0) return null;
  // The engine view frame is full resolution, so image pixels are screen
  // pixels; the browser only scales it for display.
  return {
    x: Math.min(width - 1, Math.max(0, Math.round(((clientX - r.left) / r.width) * width))),
    y: Math.min(height - 1, Math.max(0, Math.round(((clientY - r.top) / r.height) * height))),
  };
};

interface SessionContainerProps {
  session: Session;
  isSelected: boolean;
  isUserAssistSelected: boolean;
  userAssistActive: boolean;
  onSelect: (sessionId: string) => void;
  onClose: (sessionId: string) => void;
  onToggleMaximize: (sessionId: string) => void;
  onActivateUserAssist: (taskId: string, event: React.MouseEvent) => void;
  onNetworkUpdate?: (bytes: number) => void;
  inProgressTask?: Task;
  selectedFps?: number;
  /** Stream only changed screen tiles over a WebSocket instead of full /screenshot polls. */
  deltaMode?: boolean;
  /** Transport of the video stream: http (default) or webrtc (/ws/webrtc data channel). */
  streamTransport?: StreamTransport;
  /** Reports the measured delay (EMA, ms) of a transport for this session, or null. */
  onTransportDelay?: (sessionId: string, transport: StreamTransport, ms: number | null) => void;
  userAssistTaskId?: string;
  /** Width of this session in grid columns (>1 only for a widened last row). */
  gridSpan?: number;
  /** Persists a finished session recording on the backend. */
  onSaveRecording?: (payload: RecordingUpload) => Promise<RecordingInfo>;
}

const SessionContainer: React.FC<SessionContainerProps> = ({
  session,
  isSelected,
  isUserAssistSelected,
  userAssistActive,
  onSelect,
  onClose,
  onToggleMaximize,
  onActivateUserAssist,
  onNetworkUpdate,
  inProgressTask,
  selectedFps = 15, // Default to 15 FPS if not provided
  deltaMode = false,
  streamTransport = 'http',
  onTransportDelay,
  userAssistTaskId,
  gridSpan,
  onSaveRecording
}) => {
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [isFocused, setIsFocused] = useState(false);
  const [showImage, setShowImage] = useState(false);
  const [isRecording, setIsRecording] = useState(false);
  // Delta mode (WebSocket, changed tiles only): the session canvas replaces
  // the screenshot image while the stream is live. Engine view is a source
  // of the same stream (the concept space's overlay instead of the screenshot).
  const [engineViewOn, setEngineViewOn] = useState(() => isEngineView());
  const [showPixelsOn, setShowPixelsOn] = useState(() => isShowProbedPixels());
  const [deltaReady, setDeltaReady] = useState(false);

  // Cursor control: while on, the pointer over the session image is the
  // session's own pointer — its position goes out as it moves, a click or a
  // right-click goes where it happens.
  const [cursorControl, setCursorControl] = useState(false);
  const [cursorUnsupported, setCursorUnsupported] = useState(false);
  const cursorLastSend = useRef(0);
  const cursorPending = useRef<{ x: number; y: number } | null>(null);
  // At most one mouse request is in flight at a time. Movements are
  // coalesced to the newest point: a slow session must never accumulate a
  // queue of stale moves (which fills the browser's per-host connections
  // and makes the cursor stop following the pointer).
  const cursorBusy = useRef(false);
  const cursorCommands = useRef<CursorCommand[]>([]);
  const cursorMoveTimer = useRef<number | null>(null);
  const pumpCursorRef = useRef<() => void>(() => undefined);
  // Set synchronously on pointer down (before the move/press requests are
  // sent), so a quick pointer up still queues the matching release.
  const dragButtonRef = useRef<CursorButton | null>(null);

  const sendMouse = useCallback(
    (path: string, opts?: { keepalive?: boolean }) => {
      return fetch(CONFIG.getHttpUrl(session.ip, path), {
        cache: 'no-store',
        signal: AbortSignal.timeout(5000),
        ...(opts?.keepalive ? { keepalive: true } : {}),
      }).then(async (r) => {
        // Drain every response so the connection can be reused. A session
        // server from an older image has no absolute move.
        const body = await r.text().catch(() => '');
        if (r.status === 404) {
          setCursorUnsupported(true);
          return;
        }
        if (!r.ok) {
          throw new Error(`Cursor request failed (${r.status}): ${body}`);
        }
      });
    },
    [session.ip],
  );

  // Pointer input channel: /ws/input WebSocket now, the WebRTC "input" data
  // channel as soon as the peer connection is up (send() prefers it).
  useEffect(() => {
    const sender = createInputSender({
      wsUrl: CONFIG.getWsUrl(session.ip, '/ws/input'),
      getDataChannel: () => inputDcRef.current,
    });
    inputSenderRef.current = sender;
    return () => {
      sender.close();
      if (inputSenderRef.current === sender) inputSenderRef.current = null;
    };
  }, [session.ip]);

  /** Sends a pointer event on the push channel; falls back to the HTTP
   *  endpoint (the old way) when neither the data channel nor the WebSocket
   *  is open. */
  const sendCursor = useCallback(
    (e: InputEvent, fallbackPath: string): Promise<unknown> => {
      const sender = inputSenderRef.current;
      if (sender && sender.send(e)) return Promise.resolve();
      return sendMouse(fallbackPath).catch(() => undefined);
    },
    [sendMouse],
  );

  const pumpCursor = useCallback(() => {
    if (cursorBusy.current) return;

    // Press/release must run in order and ahead of ordinary moves, so a
    // click/release is never stranded behind queued pointer movements.
    const command = cursorCommands.current.shift();
    if (command) {
      cursorBusy.current = true;
      if (command.kind === 'press' || command.x !== undefined) {
        cursorLastSend.current = performance.now();
      }
      const b = command.button === 'right' ? 1 : 0;
      const run =
        command.kind === 'press'
          ? sendCursor({ t: 'move', x: command.x, y: command.y }, `mouse-move?x=${command.x}&y=${command.y}`).then(() =>
              sendCursor({ t: 'down', b }, `mouse-press?button=${command.button}`),
            )
          : command.x !== undefined && command.y !== undefined
            ? sendCursor({ t: 'move', x: command.x, y: command.y }, `mouse-move?x=${command.x}&y=${command.y}`).then(() =>
                sendCursor({ t: 'up', b }, `mouse-release?button=${command.button}`),
              )
            : sendCursor({ t: 'up', b }, `mouse-release?button=${command.button}`);
      run
        .catch(() => undefined)
        .finally(() => {
          cursorBusy.current = false;
          pumpCursorRef.current();
        });
      return;
    }

    const position = cursorPending.current;
    if (!position) return;
    const wait = 16 - (performance.now() - cursorLastSend.current);
    if (wait > 0) {
      if (cursorMoveTimer.current === null) {
        cursorMoveTimer.current = window.setTimeout(() => {
          cursorMoveTimer.current = null;
          pumpCursorRef.current();
        }, wait);
      }
      return;
    }

    cursorPending.current = null;
    cursorLastSend.current = performance.now();
    cursorBusy.current = true;
    sendCursor({ t: 'move', x: position.x, y: position.y }, `mouse-move?x=${position.x}&y=${position.y}`)
      .catch(() => undefined)
      .finally(() => {
        cursorBusy.current = false;
        pumpCursorRef.current();
      });
  }, [sendCursor]);

  useEffect(() => {
    pumpCursorRef.current = pumpCursor;
  }, [pumpCursor]);

  const handleCursorMove = (e: React.PointerEvent<FrameSurface>) => {
    if (!cursorControl) return;
    const p = sessionPoint(e.currentTarget, e.clientX, e.clientY);
    if (!p) return;
    cursorPending.current = p;
    pumpCursor();
  };

  const clearPendingCursorMove = useCallback(() => {
    cursorPending.current = null;
    if (cursorMoveTimer.current !== null) {
      window.clearTimeout(cursorMoveTimer.current);
      cursorMoveTimer.current = null;
    }
  }, []);

  const finishCursorPress = useCallback(
    (e?: React.PointerEvent<FrameSurface>) => {
      const button = dragButtonRef.current;
      if (!button) return;
      dragButtonRef.current = null;
      if (e) {
        e.preventDefault();
        e.stopPropagation();
      }
      clearPendingCursorMove();
      const p = e ? sessionPoint(e.currentTarget, e.clientX, e.clientY) : null;
      cursorCommands.current.push(p ? { kind: 'release', x: p.x, y: p.y, button } : { kind: 'release', button });
      pumpCursor();
    },
    [clearPendingCursorMove, pumpCursor],
  );

  // A drag is press at down, coalesced moves while held, release at up.
  // Pointer capture keeps the release coming even when the pointer leaves
  // the session image; blur/cancel/disable paths release too, so the remote
  // button can never stay stuck down.
  const handleCursorDown = (e: React.PointerEvent<FrameSurface>) => {
    if (!cursorControl) return;
    if (e.button !== 0 && e.button !== 2) return;
    if (dragButtonRef.current) return;
    e.preventDefault();
    e.stopPropagation();
    const p = sessionPoint(e.currentTarget, e.clientX, e.clientY);
    if (!p) return;
    const button: CursorButton = e.button === 2 ? 'right' : 'left';
    dragButtonRef.current = button;
    clearPendingCursorMove();
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* pointer capture unavailable: the window pointerup fallback releases */
    }
    cursorCommands.current.push({ kind: 'press', x: p.x, y: p.y, button });
    pumpCursor();
  };

  const handleCursorUp = (e: React.PointerEvent<FrameSurface>) => {
    if (!dragButtonRef.current) return;
    finishCursorPress(e);
  };

  const handleCursorCancel = (e: React.PointerEvent<FrameSurface>) => {
    if (!dragButtonRef.current) return;
    finishCursorPress(e);
  };

  const handleLostPointerCapture = () => {
    finishCursorPress();
  };

  // Turning cursor control off (or leaving the session/window) must release
  // a held remote button and drop any queued move.
  useEffect(() => {
    if (!cursorControl) return;
    const release = () => finishCursorPress();
    const onVisibility = () => {
      if (document.hidden) release();
    };
    window.addEventListener('blur', release);
    window.addEventListener('pointerup', release);
    window.addEventListener('pointercancel', release);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('blur', release);
      window.removeEventListener('pointerup', release);
      window.removeEventListener('pointercancel', release);
      document.removeEventListener('visibilitychange', onVisibility);
      release();
    };
  }, [cursorControl, finishCursorPress]);

  useEffect(() => {
    if (cursorControl) return;
    clearPendingCursorMove();
  }, [cursorControl, clearPendingCursorMove]);

  const [recordingElapsedMs, setRecordingElapsedMs] = useState(0);
  const [recordingSaved, setRecordingSaved] = useState(false);
  const [recordingError, setRecordingError] = useState<string | null>(null);
  const sessionRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  // At most one screenshot poll in flight: a slow session must not build a
  // backlog that fills the browser's connections and starves cursor control.
  const imageFetchInFlightRef = useRef(false);
  const placeholderRef = useRef<HTMLDivElement>(null);
  const recorderRef = useRef<SessionRecorder | null>(null);
  const deltaWsRef = useRef<WebSocket | null>(null);
  // The open WebRTC data channel, if the webrtc transport carries the stream.
  const webrtcDcRef = useRef<RTCDataChannel | null>(null);
  // The WebRTC "input" data channel (pointer events, reliable/ordered) and the
  // input sender that pushes over it, else over /ws/input, else the HTTP
  // endpoints (fallback).
  const inputDcRef = useRef<RTCDataChannel | null>(null);
  const inputSenderRef = useRef<InputSender | null>(null);
  const deltaReadyRef = useRef(false);
  // Bumped whenever the delta stream is (re)started; frames from a
  // superseded connection are dropped so they never draw over the new one.
  const deltaGenRef = useRef(0);
  const selectedFpsRef = useRef(selectedFps);
  selectedFpsRef.current = selectedFps;
  const onNetworkUpdateRef = useRef(onNetworkUpdate);
  onNetworkUpdateRef.current = onNetworkUpdate;
  const onTransportDelayRef = useRef(onTransportDelay);
  onTransportDelayRef.current = onTransportDelay;

  // The WebRTC link failed for this session: fall back to the HTTP stream of
  // the current frame mode until the transport, mode, source or connection
  // changes (which retries WebRTC).
  const [webrtcFailed, setWebrtcFailed] = useState(false);
  useEffect(() => {
    setWebrtcFailed(false);
  }, [streamTransport, deltaMode, session.ip, session.isConnected, engineViewOn, showPixelsOn]);

  // Transport + connection: WebRTC carries both frame modes over its data
  // channel; otherwise HTTP carries them (the /screenshot poll for Full, the
  // /ws/video delta WebSocket for Delta). In engine view the streams send the
  // concept space's overlay frames instead of the raw screenshot.
  const webrtcActive = streamTransport === 'webrtc' && session.isConnected && !webrtcFailed;
  const deltaActive = deltaMode && session.isConnected && !webrtcActive;
  const showCanvas = (deltaActive || webrtcActive) && deltaReady;
  // Element currently showing the session (canvas in delta mode, image else).
  const frameSurface = (): FrameSurface | null => (showCanvas ? canvasRef.current : imgRef.current);

  // Live delay badges: EMA of the HTTP frame-fetch duration and of the WebRTC
  // data-channel ping RTT, reported to the toolbar when the rounded value
  // changes (null = no live measurement).
  const httpDelayEmaRef = useRef<number | null>(null);
  const webrtcDelayEmaRef = useRef<number | null>(null);
  const reportedDelayRef = useRef<{ http: number | null; webrtc: number | null }>({
    http: null,
    webrtc: null,
  });
  const reportDelay = useCallback(
    (transport: StreamTransport, sample: number | null) => {
      if (sample === null) {
        if (transport === 'http') httpDelayEmaRef.current = null;
        else webrtcDelayEmaRef.current = null;
        if (reportedDelayRef.current[transport] !== null) {
          reportedDelayRef.current[transport] = null;
          onTransportDelayRef.current?.(session.id, transport, null);
        }
        return;
      }
      const ema = nextEma(
        transport === 'http' ? httpDelayEmaRef.current : webrtcDelayEmaRef.current,
        sample,
      );
      if (transport === 'http') httpDelayEmaRef.current = ema;
      else webrtcDelayEmaRef.current = ema;
      const rounded = Math.round(ema);
      if (reportedDelayRef.current[transport] !== rounded) {
        reportedDelayRef.current[transport] = rounded;
        onTransportDelayRef.current?.(session.id, transport, rounded);
      }
    },
    [session.id],
  );
  const reportDelayRef = useRef(reportDelay);
  reportDelayRef.current = reportDelay;

  // Wheel with cursor control: the wheel scrolls the session's screen under
  // the pointer, not this page. Wheel notches are accumulated from pixel
  // deltas so a trackpad's small moves add up to a notch. Native listeners
  // are used because React's wheel listener is passive: preventDefault there
  // would not stop the page itself from scrolling.
  const wheelAccum = useRef({ x: 0, y: 0 });
  useEffect(() => {
    if (!cursorControl) {
      wheelAccum.current = { x: 0, y: 0 };
      return;
    }
    const elements = [imgRef.current, canvasRef.current].filter(
      (el): el is FrameSurface => el !== null,
    );
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const el = e.currentTarget as FrameSurface;
      const r = el.getBoundingClientRect();
      const { width, height } = surfaceSize(el);
      if (!width || !height || r.width === 0 || r.height === 0) return;
      const x = Math.min(width - 1, Math.max(0, Math.round(((e.clientX - r.left) / r.width) * width)));
      const y = Math.min(height - 1, Math.max(0, Math.round(((e.clientY - r.top) / r.height) * height)));
      // deltaMode: 0 = pixels, 1 = lines, 2 = pages; about 100 px a notch.
      const unit = e.deltaMode === 1 ? 40 : e.deltaMode === 2 ? 400 : 1;
      wheelAccum.current.y += e.deltaY * unit;
      wheelAccum.current.x += e.deltaX * unit;
      const dy = Math.trunc(wheelAccum.current.y / 100);
      const dx = Math.trunc(wheelAccum.current.x / 100);
      if (dy === 0 && dx === 0) return;
      wheelAccum.current.y -= dy * 100;
      wheelAccum.current.x -= dx * 100;
      const sender = inputSenderRef.current;
      if (sender && sender.send({ t: 'move', x, y })) {
        sender.send({ t: 'wheel', dx, dy });
        return;
      }
      fetch(CONFIG.getHttpUrl(session.ip, `mouse-scroll?x=${x}&y=${y}&dy=${dy}&dx=${dx}`)).catch(
        () => undefined,
      );
    };
    elements.forEach((el) => el.addEventListener('wheel', onWheel, { passive: false }));
    return () => elements.forEach((el) => el.removeEventListener('wheel', onWheel));
  }, [cursorControl, session.ip]);
  const recordingStartedAtRef = useRef(0);
  const recordingNameRef = useRef<string | undefined>(undefined);
  const recordingStreamedRef = useRef(false);
  const onSaveRecordingRef = useRef(onSaveRecording);

  useEffect(() => {
    onSaveRecordingRef.current = onSaveRecording;
  }, [onSaveRecording]);

  // Flush a stopped recording and upload it to the backend.
  const finalizeRecording = useCallback(
    async (recorder: SessionRecorder) => {
      let blob: Blob;
      try {
        blob = await recorder.stop();
      } catch (error) {
        console.error('Failed to finalize session recording:', error);
        return;
      }
      const streamed = recordingStreamedRef.current;
      recordingStreamedRef.current = false;
      recordingNameRef.current = undefined;
      if (streamed) {
        // Chunks were already flushed append-only to disk.
        if (!recorderRef.current) {
          setRecordingSaved(true);
          window.setTimeout(() => setRecordingSaved(false), 2500);
        }
        return;
      }
      if (!blob.size) {
        return;
      }

      const save = onSaveRecordingRef.current;
      if (!save) {
        console.warn('Session recording discarded: no save handler available');
        return;
      }

      try {
        await save({
          sessionId: session.id,
          sessionIp: session.ip,
          startedAt: recorder.startedAt,
          blob
        });
        if (!recorderRef.current) {
          setRecordingSaved(true);
          window.setTimeout(() => setRecordingSaved(false), 2500);
        }
      } catch (error) {
        console.error('Failed to save session recording:', error);
        setRecordingError('Recording could not be saved');
      }
    },
    [session.id, session.ip]
  );

  // Keep a stable ref so unmount cleanup can finish an in-flight recording.
  const finalizeRecordingRef = useRef(finalizeRecording);
  useEffect(() => {
    finalizeRecordingRef.current = finalizeRecording;
  }, [finalizeRecording]);

  // Closing the session (or unmounting) while recording still saves the video.
  useEffect(() => {
    return () => {
      const recorder = recorderRef.current;
      if (recorder) {
        recorderRef.current = null;
        void finalizeRecordingRef.current(recorder);
      }
    };
  }, []);

  // Elapsed-time ticker for the recording indicator.
  useEffect(() => {
    if (!isRecording) {
      setRecordingElapsedMs(0);
      return;
    }
    const update = () => setRecordingElapsedMs(Date.now() - recordingStartedAtRef.current);
    update();
    const id = window.setInterval(update, 250);
    return () => window.clearInterval(id);
  }, [isRecording]);

  // Handle session click
  const handleSessionClick = () => {
    onSelect(session.id);
    
    // In mobile mode, check if session is partially visible and scroll to make it fully visible
    const isMobileMode = window.innerWidth < 1100;
    if (isMobileMode) {
      // Add a small delay to ensure DOM has updated after selection
      setTimeout(() => {
        const sessionElement = document.querySelector(`[data-session-id="${session.id}"]`) as HTMLElement;
        const mainContentElement = document.querySelector('.main-content') as HTMLElement;
        
        if (sessionElement && mainContentElement) {
          const sessionRect = sessionElement.getBoundingClientRect();
          const mainContentRect = mainContentElement.getBoundingClientRect();
          
          // Check if session is partially visible (top or bottom edge is outside viewport)
          const isPartiallyVisible = (
            sessionRect.top < mainContentRect.top ||
            sessionRect.bottom > mainContentRect.top + mainContentRect.height
          );
          
          // If partially visible, scroll to center it in viewport
          if (isPartiallyVisible) {
            const scrollTop = sessionRect.top - mainContentRect.top - (mainContentRect.height - sessionRect.height) / 2;
            mainContentElement.scrollTop = scrollTop;
            
            // Also try scrollIntoView as a fallback
            sessionElement.scrollIntoView({
              behavior: 'smooth',
              block: 'center',
              inline: 'nearest'
            });
          }
        }
      }, 100);
    }
  };

  // Handle close button click
  const handleCloseClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    onClose(session.id);
  };

  // Handle maximize button click
  const handleMaximizeClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    console.log(`Maximize button clicked for session: ${session.id}`);
    onToggleMaximize(session.id);
  };

  // Handle user assist button click
  const handleUserAssistClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    // Find in-progress task for this session
    if (inProgressTask) {
      onActivateUserAssist(inProgressTask.id, e);
    }
  };

  // Start/stop recording the already-streamed session frames.
  const handleRecordClick = (e: React.MouseEvent) => {
    e.stopPropagation();

    if (recorderRef.current) {
      const recorder = recorderRef.current;
      recorderRef.current = null;
      setIsRecording(false);
      setRecordingError(null);
      void finalizeRecording(recorder);
      return;
    }

    const image = frameSurface();
    const imageWidth = image ? surfaceSize(image).width : 0;
    if (!session.isConnected || !image || !imageWidth) {
      setRecordingError('No frames to record yet');
      return;
    }

    const startedAt = Date.now();
    recordingNameRef.current = undefined;
    const canStream = Boolean(onSaveRecordingRef.current);
    recordingStreamedRef.current = canStream;
    const recorder = createSessionRecorder(image, selectedFps, canStream ? {
      timesliceMs: 3000,
      onChunk: async (chunk: Blob) => {
        const save = onSaveRecordingRef.current;
        if (!save || !chunk.size) return;
        const info = await save({
          sessionId: session.id,
          sessionIp: session.ip,
          startedAt,
          blob: chunk,
          append: true,
          name: recordingNameRef.current,
        });
        if (info?.name && !recordingNameRef.current) {
          recordingNameRef.current = info.name;
        }
      },
    } : undefined);
    if (!recorder) {
      setRecordingError('Recording is not supported by this browser');
      return;
    }

    setRecordingError(null);
    setRecordingSaved(false);
    recorderRef.current = recorder;
    recordingStartedAtRef.current = recorder.startedAt;
    setIsRecording(true);
  };

  // Every frame the stream delivers is pushed into the encoder.
  const recordCurrentFrame = () => {
    const recorder = recorderRef.current;
    const source = frameSurface();
    if (recorder && source) {
      recorder.drawFrame(source);
    }
  };

  // Every screenshot (or delta canvas frame) delivered is pushed into the encoder.
  const handleImageLoad = () => {
    recordCurrentFrame();
  };

  // Handle session fullscreen
  const handleFullscreen = () => {
    const surface = frameSurface();
    if (surface) {
      if (!isFullscreen) {
        if (surface.requestFullscreen) {
          surface.requestFullscreen();
        } else if ((surface as any).webkitRequestFullscreen) {
          (surface as any).webkitRequestFullscreen();
        } else if ((surface as any).mozRequestFullScreen) {
          (surface as any).mozRequestFullScreen();
        } else if ((surface as any).msRequestFullscreen) {
          (surface as any).msRequestFullscreen();
        }
        setIsFullscreen(true);
      } else {
        if (document.exitFullscreen) {
          document.exitFullscreen();
        } else if ((document as any).webkitExitFullscreen) {
          (document as any).webkitExitFullscreen();
        } else if ((document as any).mozCancelFullScreen) {
          (document as any).mozCancelFullScreen();
        } else if ((document as any).msExitFullscreen) {
          (document as any).msExitFullscreen();
        }
        setIsFullscreen(false);
      }
    }
  };

  // Fetch image for a specific session (matching original JavaScript)
  const fetchSessionImage = async (endpoint: string) => {
    if (imageFetchInFlightRef.current) return;
    imageFetchInFlightRef.current = true;
    const startedAt = performance.now();
    try {
      const response = await fetch(CONFIG.getHttpUrl(session.ip, sessionFrameEndpoint(endpoint, selectedFps)));
      if (!response.ok) throw new Error(`Failed to fetch ${endpoint} from ${session.ip}`);

      // Get blob first and track network usage
      const blob = await response.blob();
      // Delay of the received frame for the http badge: request → data in hand.
      reportDelayRef.current('http', performance.now() - startedAt);
      const imageUrl = URL.createObjectURL(blob);
      
      // Track network usage
      if (onNetworkUpdate) {
        onNetworkUpdate(blob.size);
      }
      
      // Revoke previous URL to prevent memory leaks
      if (imgRef.current?.src) {
        URL.revokeObjectURL(imgRef.current.src);
      }
      
      if (imgRef.current) {
        imgRef.current.src = imageUrl;
      }
      // Visibility is React state only (the className below): touching the
      // classList here would fight React — a fetch landing after delta mode
      // took over un-hid the <img>, so the screenshot and the delta canvas
      // were both shown, side by side, and the session image appeared
      // shifted by half a screen.
      setShowImage(true);
    } catch (error) {
      console.error(`Error fetching image from ${session.ip}:`, error);
      setShowImage(false);
    } finally {
      imageFetchInFlightRef.current = false;
    }
  };

  // Start/stop video for a session (matching original JavaScript)
  const toggleSessionVideoLoop = (endpoint: string) => {
    if (session.videoInterval) {
      clearInterval(session.videoInterval);
      session.videoInterval = undefined;
      return false;
    } else {
      session.videoInterval = setInterval(() => {
        fetchSessionImage(endpoint);
      }, sessionFrameIntervalMs(selectedFps)) as unknown as number; // Use selected FPS
      return true;
    }
  };

  // Start video streaming (matching original JavaScript)
  const startSessionVideo = (endpoint: string) => {
    if (!session.videoInterval) {
      session.videoInterval = setInterval(() => {
        fetchSessionImage(endpoint);
      }, sessionFrameIntervalMs(selectedFps)) as unknown as number; // Use selected FPS
    }
  };

  // Auto-start video when session becomes connected. While delta mode is on
  // (or the WebRTC transport carries the stream) the streams below take over
  // and the screenshot poll stays off.
  useEffect(() => {
    if (session.isConnected && !deltaActive && !webrtcActive) {
      // Start video streaming immediately when connected
      console.log(`Starting video stream for ${session.ip}`);
      startSessionVideo('screenshot');
      // Also fetch initial image
      fetchSessionImage('screenshot');
    } else {
      // Stop the poll when disconnected or when the delta stream takes over
      if (session.videoInterval) {
        clearInterval(session.videoInterval);
        session.videoInterval = undefined;
      }
      if (!session.isConnected) {
        // Reset to show placeholder
        setShowImage(false);
      }
    }
    
    return () => {
      if (session.videoInterval) {
        clearInterval(session.videoInterval);
        session.videoInterval = undefined;
      }
    };
  }, [session.isConnected, session.ip, userAssistTaskId, deltaActive, webrtcActive]);

  // Switching between the host screenshot and the engine view (or toggling the
  // pixel overlay) restarts the stream with the other source and rate. In
  // delta mode the WebSocket below reconnects with the new source instead.
  useEffect(() => {
    setEngineViewOn(isEngineView());
    setShowPixelsOn(isShowProbedPixels());
    return subscribeEngineView(() => {
      setEngineViewOn(isEngineView());
      setShowPixelsOn(isShowProbedPixels());
      if (session.videoInterval) {
        clearInterval(session.videoInterval);
        session.videoInterval = undefined;
      }
      if (session.isConnected && !deltaMode && !webrtcActive) {
        // One full frame right away from the new source (no stale tiles).
        startSessionVideo('screenshot');
        fetchSessionImage('screenshot');
      }
    });
  }, [session.isConnected, deltaMode, webrtcActive]);

  // Also start video when component mounts if session is already connected
  useEffect(() => {
    if (session.isConnected && !session.videoInterval && !deltaActive && !webrtcActive) {
      console.log(`Session already connected, starting video stream for ${session.ip}`);
      startSessionVideo('screenshot');
      fetchSessionImage('screenshot');
    }
  }, []);

  // --- Delta mode: changed tiles over a WebSocket -------------------------

  // Draw a merged delta state onto the session canvas: an optional full JPEG
  // frame (kind 2) plus the newest JPEG for each changed tile (kind 1) since
  // the last draw. Tiles decode in parallel and are drawn in one pass — a
  // moved window changes dozens of tiles, and awaiting them one by one made
  // each frame take hundreds of milliseconds.
  const drawDeltaState = useCallback(async (
    full: ArrayBuffer | null,
    tiles: Array<{ x: number; y: number; buf: ArrayBuffer }>,
    width: number,
    height: number,
    gen: number,
  ) => {
    const canvas = canvasRef.current;
    if (!canvas || gen !== deltaGenRef.current || !width || !height) return;
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const decode = (buf: ArrayBuffer) =>
      createImageBitmap(new Blob([buf], { type: 'image/jpeg' })).catch(() => null);

    if (full) {
      const bitmap = await decode(full);
      if (bitmap) {
        try {
          // The stream may have been replaced while the JPEG decoded: never
          // paint a superseded source onto the shared canvas.
          if (gen !== deltaGenRef.current) return;
          ctx.drawImage(bitmap, 0, 0);
        } finally {
          bitmap.close();
        }
      }
    }

    if (tiles.length > 0) {
      if (gen !== deltaGenRef.current) return;
      const bitmaps = await Promise.all(tiles.map((t) => decode(t.buf)));
      try {
        if (gen !== deltaGenRef.current) return;
        for (let i = 0; i < tiles.length; i++) {
          const bitmap = bitmaps[i];
          if (bitmap) ctx.drawImage(bitmap, tiles[i].x, tiles[i].y);
        }
      } finally {
        for (const bitmap of bitmaps) bitmap?.close();
      }
    }

    if (canvasRef.current !== canvas || gen !== deltaGenRef.current) return;
    if (!deltaReadyRef.current) {
      deltaReadyRef.current = true;
      setDeltaReady(true);
      setShowImage(true);
    }
    const recorder = recorderRef.current;
    if (recorder) recorder.drawFrame(canvas);
  }, []);

  // Frames from the /ws/video stream and the WebRTC data channel are
  // coalesced here into the state the next draw needs: the newest full frame
  // (it supersedes everything before it) plus the newest JPEG for each
  // changed tile. Applying the merged state is the same as applying every
  // frame in order, but a client that fell behind catches up at once instead
  // of replaying a backlog of stale frames (which looked like a slideshow
  // while a window was dragged).
  const pendingFrameRef = useRef({
    full: null as ArrayBuffer | null,
    tiles: new Map<string, { x: number; y: number; buf: ArrayBuffer }>(),
    width: 0,
    height: 0,
    drawing: false,
  });

  const drawPending = useCallback(
    async (gen: number) => {
      const pending = pendingFrameRef.current;
      if (pending.drawing) return;
      pending.drawing = true;
      try {
        while (gen === deltaGenRef.current && (pending.full !== null || pending.tiles.size > 0)) {
          const full = pending.full;
          const tiles = Array.from(pending.tiles.values());
          const width = pending.width;
          const height = pending.height;
          pending.full = null;
          pending.tiles = new Map();
          await drawDeltaState(full, tiles, width, height, gen);
        }
      } catch (error) {
        console.error(`Error drawing delta frame from ${session.ip}:`, error);
      } finally {
        pending.drawing = false;
      }
    },
    [drawDeltaState, session.ip],
  );

  // One binary frame message (kind 1 tiles or kind 2 full JPEG) onto the
  // canvas. Fed by the /ws/video delta stream and by the WebRTC data channel.
  const enqueueFrame = useCallback(
    (data: ArrayBuffer, gen: number) => {
      if (gen !== deltaGenRef.current) return;
      if (data.byteLength < 9) return;
      const pending = pendingFrameRef.current;
      const view = new DataView(data);
      const kind = view.getUint8(0);
      const width = view.getUint16(5);
      const height = view.getUint16(7);
      if (!width || !height) return;
      pending.width = width;
      pending.height = height;
      if (kind === 2) {
        if (data.byteLength < 13) return;
        const length = view.getUint32(9);
        if (13 + length > data.byteLength) return;
        pending.full = data.slice(13, 13 + length);
        pending.tiles.clear();
      } else if (kind === 1) {
        if (data.byteLength < 11) return;
        const count = view.getUint16(9);
        let offset = 11;
        for (let i = 0; i < count; i++) {
          if (offset + 12 > data.byteLength) break;
          const x = view.getUint16(offset);
          const y = view.getUint16(offset + 2);
          const length = view.getUint32(offset + 8);
          offset += 12;
          if (offset + length > data.byteLength) break;
          pending.tiles.set(`${x},${y}`, { x, y, buf: data.slice(offset, offset + length) });
          offset += length;
        }
      } else {
        return;
      }
      void drawPending(gen);
    },
    [drawPending],
  );

  // Open the delta WebSocket while delta mode is on for this connected
  // session and the HTTP transport is in use. Nothing here runs in the
  // default (full screenshot) mode or when WebRTC carries the stream. In
  // engine view the stream sends the concept space's overlay frames instead
  // of the raw screenshot (?engine=1, plus ?pixels=1 for the probed pixels).
  useEffect(() => {
    // Inactive: do not touch the shared generation — the WebRTC effect (in
    // either order) still owns the canvas and must not be superseded.
    if (!deltaActive) return;
    const gen = ++deltaGenRef.current;
    deltaReadyRef.current = false;
    setDeltaReady(false);

    // The WebSocket replaces the full-screenshot poll for this session.
    if (session.videoInterval) {
      clearInterval(session.videoInterval);
      session.videoInterval = undefined;
    }

    let cancelled = false;
    let retryTimer: number | undefined;
    let pingTimer: number | undefined;

    const connect = () => {
      if (cancelled) return;
      let path = `/ws/video?fps=${selectedFpsRef.current}`;
      if (engineViewOn) {
        path += '&engine=1';
        if (showPixelsOn) path += '&pixels=1';
      }
      const ws = new WebSocket(CONFIG.getWsUrl(session.ip, path));
      ws.binaryType = 'arraybuffer';
      deltaWsRef.current = ws;

      // Latency probe for the http badge in delta mode: the stream answers
      // {"type":"ping","t":<n>} with {"type":"pong","t":<n>} (in full mode
      // the badge uses the /screenshot fetch duration instead).
      ws.onopen = () => {
        if (pingTimer !== undefined) window.clearInterval(pingTimer);
        const ping = () => {
          if (ws.readyState !== WebSocket.OPEN) return;
          try {
            ws.send(JSON.stringify({ type: 'ping', t: performance.now() }));
          } catch {
            /* closed between the check and the send */
          }
        };
        ping();
        pingTimer = window.setInterval(ping, 500);
      };

      ws.onmessage = (event: MessageEvent) => {
        if (gen !== deltaGenRef.current) return; // superseded connection
        if (typeof event.data === 'string') {
          try {
            const msg = JSON.parse(event.data);
            if (msg && msg.type === 'pong' && typeof msg.t === 'number') {
              reportDelayRef.current('http', Math.max(0, performance.now() - msg.t));
            }
          } catch {
            /* not JSON: ignore */
          }
          return;
        }
        const data = event.data as ArrayBuffer;
        onNetworkUpdateRef.current?.(data.byteLength);
        enqueueFrame(data, gen);
      };

      ws.onclose = () => {
        if (pingTimer !== undefined) {
          window.clearInterval(pingTimer);
          pingTimer = undefined;
        }
        if (gen !== deltaGenRef.current) return; // a newer stream owns the canvas
        if (deltaWsRef.current === ws) deltaWsRef.current = null;
        deltaReadyRef.current = false;
        setDeltaReady(false);
        if (!cancelled) {
          retryTimer = window.setTimeout(connect, 1500);
        }
      };

      ws.onerror = () => {
        try {
          ws.close();
        } catch {
          /* already closed */
        }
      };
    };

    connect();

    return () => {
      cancelled = true;
      deltaGenRef.current++;
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
      if (pingTimer !== undefined) window.clearInterval(pingTimer);
      const ws = deltaWsRef.current;
      deltaWsRef.current = null;
      if (ws) ws.close();
    };
  }, [deltaActive, session.ip, engineViewOn, showPixelsOn, enqueueFrame]);

  // Open the WebRTC link while the webrtc transport is selected for this
  // connected session: JSON signalling over /ws/webrtc, frames over the
  // unreliable "video" data channel (Full = kind-2 whole frames, Delta = the
  // /ws/video tile wire format) drawn by the same canvas as the delta stream.
  // A failed or closed link falls back to the HTTP stream of the same frame
  // mode and stops showing a live webrtc delay.
  useEffect(() => {
    if (!webrtcActive) {
      // Inactive: leave the generation alone (the delta WebSocket owns the
      // canvas) and clear the live webrtc delay.
      reportDelayRef.current('webrtc', null);
      return;
    }
    const gen = ++deltaGenRef.current;
    deltaReadyRef.current = false;
    setDeltaReady(false);

    // The data channel replaces the full-screenshot poll for this session.
    if (session.videoInterval) {
      clearInterval(session.videoInterval);
      session.videoInterval = undefined;
    }

    let cancelled = false;
    let cleaned = false;
    let ws: WebSocket | null = null;
    let pc: RTCPeerConnection | null = null;
    let channel: RTCDataChannel | null = null;
    let inputDc: RTCDataChannel | null = null;
    let pingTimer: number | undefined;
    let failTimer: number | undefined;

    const stopLink = () => {
      if (pingTimer !== undefined) {
        window.clearInterval(pingTimer);
        pingTimer = undefined;
      }
      if (failTimer !== undefined) {
        window.clearTimeout(failTimer);
        failTimer = undefined;
      }
      if (channel) {
        const dc = channel;
        channel = null;
        try {
          dc.close();
        } catch {
          /* already closed */
        }
      }
      if (pc) {
        const peer = pc;
        pc = null;
        try {
          peer.close();
        } catch {
          /* already closed */
        }
      }
      if (ws) {
        const socket = ws;
        ws = null;
        try {
          socket.close();
        } catch {
          /* already closed */
        }
      }
      webrtcDcRef.current = null;
      if (inputDcRef.current === inputDc) inputDcRef.current = null;
      if (inputDc) {
        try {
          inputDc.close();
        } catch {
          /* already closed */
        }
      }
    };

    // Data-channel / connection failure: fall back to the HTTP stream (the
    // poll for Full, /ws/video for Delta) and clear the webrtc badge.
    const fallback = () => {
      if (cancelled || cleaned) return;
      cleaned = true;
      stopLink();
      reportDelayRef.current('webrtc', null);
      setWebrtcFailed(true);
    };

    const connect = () => {
      if (cancelled || cleaned) return;
      let path = `/ws/webrtc?fps=${selectedFpsRef.current}&mode=${deltaMode ? 'delta' : 'full'}`;
      if (engineViewOn) {
        path += '&engine=1';
        if (showPixelsOn) path += '&pixels=1';
      }
      let socket: WebSocket;
      let peer: RTCPeerConnection;
      let dc: RTCDataChannel;
      try {
        socket = new WebSocket(CONFIG.getWsUrl(session.ip, path));
        peer = new RTCPeerConnection({ iceServers: [] });
        // The offerer creates the channel (an SDP answer cannot add an
        // m-line): unordered and without retransmits, like a frame stream.
        dc = peer.createDataChannel('video', { ordered: false, maxRetransmits: 0 });
        // Pointer input rides a second, reliable and ordered channel on the
        // same peer connection (binary frames, see inputChannel.ts): the
        // lowest-latency path for the session view.
        inputDc = peer.createDataChannel('input', { ordered: true });
        inputDcRef.current = inputDc;
      } catch (error) {
        console.error(`WebRTC is not available for ${session.ip}:`, error);
        fallback();
        return;
      }
      ws = socket;
      pc = peer;
      channel = dc;
      webrtcDcRef.current = dc;
      dc.binaryType = 'arraybuffer';

      const pendingCandidates: RTCIceCandidateInit[] = [];
      let remoteSet = false;

      dc.onopen = () => {
        if (cancelled || cleaned) return;
        if (failTimer !== undefined) {
          window.clearTimeout(failTimer);
          failTimer = undefined;
        }
        // Latency probe for the webrtc badge: the RTT of a ping/pong pair.
        const ping = () => {
          if (dc.readyState !== 'open') return;
          try {
            dc.send(JSON.stringify({ type: 'ping', t: performance.now() }));
          } catch {
            /* closed between the check and the send */
          }
        };
        ping();
        pingTimer = window.setInterval(ping, 500);
      };

      dc.onmessage = (event: MessageEvent) => {
        if (cancelled || cleaned || gen !== deltaGenRef.current) return;
        if (typeof event.data === 'string') {
          try {
            const msg = JSON.parse(event.data);
            if (msg && msg.type === 'pong' && typeof msg.t === 'number') {
              reportDelayRef.current('webrtc', Math.max(0, performance.now() - msg.t));
            }
          } catch {
            /* not JSON: ignore */
          }
          return;
        }
        const data = event.data as ArrayBuffer;
        onNetworkUpdateRef.current?.(data.byteLength);
        enqueueFrame(data, gen);
      };

      dc.onclose = () => {
        if (cancelled || cleaned) return;
        fallback();
      };

      peer.onicecandidate = (event) => {
        if (cancelled || cleaned) return;
        if (event.candidate && socket.readyState === WebSocket.OPEN) {
          socket.send(JSON.stringify({ type: 'candidate', candidate: event.candidate.toJSON() }));
        }
      };

      peer.oniceconnectionstatechange = () => {
        if (cancelled || cleaned) return;
        if (peer.iceConnectionState === 'failed') fallback();
      };

      socket.onopen = () => {
        void (async () => {
          try {
            const offer = await peer.createOffer();
            await peer.setLocalDescription(offer);
            if (cancelled || cleaned || socket.readyState !== WebSocket.OPEN) return;
            const local = peer.localDescription;
            socket.send(
              JSON.stringify({
                type: 'offer',
                sdp: local
                  ? { type: local.type, sdp: local.sdp }
                  : { type: offer.type, sdp: offer.sdp },
              }),
            );
          } catch (error) {
            console.error(`WebRTC offer failed for ${session.ip}:`, error);
            fallback();
          }
        })();
      };

      socket.onmessage = (event: MessageEvent) => {
        if (cancelled || cleaned || typeof event.data !== 'string') return;
        let msg: any;
        try {
          msg = JSON.parse(event.data);
        } catch {
          return;
        }
        if (!msg || typeof msg !== 'object') return;
        if (msg.type === 'answer' && msg.sdp) {
          void (async () => {
            try {
              await peer.setRemoteDescription(msg.sdp);
              remoteSet = true;
              for (const cand of pendingCandidates.splice(0)) {
                try {
                  await peer.addIceCandidate(cand);
                } catch {
                  /* stale candidate */
                }
              }
            } catch (error) {
              console.error(`WebRTC answer failed for ${session.ip}:`, error);
              fallback();
            }
          })();
        } else if (msg.type === 'candidate' && msg.candidate) {
          if (!remoteSet) {
            pendingCandidates.push(msg.candidate as RTCIceCandidateInit);
          } else {
            void peer.addIceCandidate(msg.candidate as RTCIceCandidateInit).catch(() => undefined);
          }
        } else if (msg.type === 'error') {
          console.error(`WebRTC signalling error from ${session.ip}: ${msg.message}`);
          fallback();
        }
      };

      socket.onclose = () => {
        if (cancelled || cleaned) return;
        fallback();
      };

      socket.onerror = () => {
        try {
          socket.close();
        } catch {
          /* already closed */
        }
      };

      // A link that never opens falls back to the HTTP stream.
      failTimer = window.setTimeout(() => {
        failTimer = undefined;
        if (cancelled || cleaned) return;
        if (!channel || channel.readyState !== 'open') fallback();
      }, 8000);
    };

    connect();

    return () => {
      cancelled = true;
      deltaGenRef.current++;
      stopLink();
      reportDelayRef.current('webrtc', null);
    };
  }, [webrtcActive, session.ip, engineViewOn, showPixelsOn, deltaMode, enqueueFrame]);

  // The FPS selector doubles as the stream's capture rate (the delta
  // WebSocket and the WebRTC data channel).
  useEffect(() => {
    const ws = deltaWsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: 'fps', fps: selectedFps }));
    }
    const dc = webrtcDcRef.current;
    if (dc && dc.readyState === 'open') {
      try {
        dc.send(JSON.stringify({ type: 'fps', fps: selectedFps }));
      } catch {
        /* closed between the check and the send */
      }
    }
  }, [selectedFps]);

  // Add event listeners for focus/blur
  useEffect(() => {
    const handleFocus = () => setIsFocused(true);
    const handleBlur = () => setIsFocused(false);

    const container = sessionRef.current;
    if (container) {
      container.addEventListener('focus', handleFocus);
      container.addEventListener('blur', handleBlur);
    }

    return () => {
      if (container) {
        container.removeEventListener('focus', handleFocus);
        container.removeEventListener('blur', handleBlur);
      }
    };
  }, []);

  return (
    <div
      ref={sessionRef}
      className={`session-container ${isSelected ? 'selected' : ''} ${isUserAssistSelected ? 'user-assist-active' : ''} ${session.maximized ? 'maximized' : ''}`}
      style={{
        borderColor: isUserAssistSelected ? '#FFC107' : (isSelected ? '#4CAF50' : undefined),
        boxShadow: isUserAssistSelected ? '0 0 0 2px rgba(255, 193, 7, 0.5)' : undefined,
        // Set by the workspace grid; a widened session covers several columns.
        gridColumn: gridSpan && gridSpan > 1 ? `span ${gridSpan}` : undefined
      }}
      data-session-id={session.id}
      onClick={handleSessionClick}
      tabIndex={0}
    >
      {/* Session Header - matching original design */}
      <div className="session-header">
        <span className={`connection-status ${session.isConnected ? 'connected' : 'disconnected'}`}></span>
        <span>Session: {session.ip}</span>
        <button
          type="button"
          className={`cursor-btn ${cursorControl ? 'active' : ''}`}
          title={
            cursorUnsupported
              ? "This session's server is an older build without cursor control — rebuild its image"
              : cursorControl
                ? 'Stop controlling the cursor in this session'
                : 'Control the cursor in this session: move over the image, click, right-click'
          }
          aria-pressed={cursorControl}
          onClick={() => setCursorControl((v) => !v)}
        >
          <svg viewBox="0 0 16 16" aria-hidden="true">
            <path d="M3 1.5 12.5 8 8.3 8.9 10.6 13.6 8.6 14.5 6.4 9.8 3 12.5Z" fill="currentColor" />
          </svg>
        </button>
        <button
          type="button"
          className={`rec-btn ${isRecording ? 'recording' : ''} ${recordingSaved ? 'saved' : ''}`}
          title={
            recordingError ||
            (isRecording
              ? `Stop recording (${formatRecordingTime(recordingElapsedMs)})`
              : 'Start recording this session')
          }
          onClick={handleRecordClick}
        >
          <span className="rec-label">Rec</span>
          <span className="rec-dot" aria-hidden="true" />
          {isRecording && (
            <span className="rec-time">{formatRecordingTime(recordingElapsedMs)}</span>
          )}
        </button>
        <button className="session-close" onClick={handleCloseClick}>×</button>
      </div>

      {/* Session Content - matching original structure exactly */}
      <div className="session-content">
        {/* Screenshot placeholder */}
        <div 
          ref={placeholderRef}
          className={`screenshot-placeholder ${showImage || showCanvas ? 'hidden' : ''}`}
        >
          Video stream will appear here
        </div>
        
        {/* Screenshot container with overlay */}
        <div className="screenshot-container">
          {/* Screenshot image */}
          <img
            ref={imgRef}
            className={`screenshot-img ${showImage && !showCanvas ? '' : 'hidden'} ${cursorControl ? 'cursor-controlled' : ''}`}
            alt={`Video stream from ${session.ip}`}
            draggable={false}
            onDoubleClick={cursorControl ? undefined : handleFullscreen}
            onPointerMove={handleCursorMove}
            onPointerDown={cursorControl ? handleCursorDown : undefined}
            onPointerUp={cursorControl ? handleCursorUp : undefined}
            onPointerCancel={cursorControl ? handleCursorCancel : undefined}
            onLostPointerCapture={cursorControl ? handleLostPointerCapture : undefined}
            onContextMenu={cursorControl ? (e) => e.preventDefault() : undefined}
            onLoad={handleImageLoad}
          />

          {/* Delta mode canvas: changed tiles from /ws/video are drawn here */}
          <canvas
            ref={canvasRef}
            className={`screenshot-canvas ${showCanvas ? '' : 'hidden'} ${cursorControl ? 'cursor-controlled' : ''}`}
            aria-label={`Video stream from ${session.ip}`}
            onDoubleClick={cursorControl ? undefined : handleFullscreen}
            onPointerMove={handleCursorMove}
            onPointerDown={cursorControl ? handleCursorDown : undefined}
            onPointerUp={cursorControl ? handleCursorUp : undefined}
            onPointerCancel={cursorControl ? handleCursorCancel : undefined}
            onLostPointerCapture={cursorControl ? handleLostPointerCapture : undefined}
            onContextMenu={cursorControl ? (e) => e.preventDefault() : undefined}
          />
          
          {/* Image size container */}
          <div className="image-size-container">
            {/* Screenshot overlay with buttons */}
            <div className="screenshot-overlay">
              {/* Maximize button */}
              <button
                className="fullscreen-button"
                title="Maximize session (M)"
                onClick={handleMaximizeClick}
              >
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                  <path d="M8 3v3a2 2 0 0 1-2 2H3m18 0h-3a2 2 0 0 1-2-2V3m0 18v-3a2 2 0 0 1 2-2h3M3 16h3a2 2 0 0 1 2 2v3"></path>
                </svg>
              </button>
              
              {/* Fullscreen button */}
              <button
                className="fullscreen-button"
                title="Toggle fullscreen (F)"
                onClick={handleFullscreen}
              >
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                  <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"></path>
                </svg>
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};

export default SessionContainer;
