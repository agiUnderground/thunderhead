import React, { useState, useEffect, useRef } from 'react';
import { ExecutionEngineOption, WhisperStatus, api, getStoredToken } from '../api';
import { CONFIG } from '../config';
import { VoiceRecorder, VoiceRecorderCallbacks } from '../voice';
import { setVoiceTestHandlers, setVoiceTestState, updateVoiceTestState } from '../voiceBridge';
import BuildVersions, { useBackendVersion } from './BuildVersions';
import './ChatFieldset.css';

interface ModelOption {
  id: string;
  provider: string;
  hasCredentials: boolean;
  free?: boolean;
  thinkingLevels?: string[];
  defaultThinkingLevel?: string;
}

interface Task {
  id: string;
  status: string;
  message: string;
  model?: string;
  sessionId?: string;
  sessionIp?: string; // Store the IP directly to preserve session info
  sequenceNumber?: number;
  createdAt?: number;
  completedAt?: number; // Store when task was completed or cancelled
  timerInterval?: number;
  isPlaceholder?: boolean; // Flag to identify placeholder tasks
  originalMessage?: string; // Store original message to match with backend response
}

interface ChatFieldsetProps {
  selectedSessionIp: string | null;
  userAssistActive: boolean;
  onSendMessage: (message: string, isUserAssist: boolean) => Promise<boolean>;
  onToggleSettings: () => void;
  onToggleUserAssist: (taskId?: string, event?: React.MouseEvent) => void;
  serverOffline: boolean;
  selectedSessionId?: string | null;
  tasks?: Task[];
  onActivateUserAssist?: (taskId: string, event?: React.MouseEvent) => void;
  onDeactivateUserAssist?: () => void;
  availableModels?: ModelOption[];
  selectedModel?: string;
  onSelectModel?: (modelId: string, provider: string) => void;
  selectedThinkingLevel?: string;
  onSelectThinkingLevel?: (level: string) => void;
  availableEngines?: ExecutionEngineOption[];
  selectedEngineName?: string;
  selectedEngineVersion?: string;
  onSelectEngine?: (name: string, version: string) => void;
  /** "<provider>/<model id>" keys starred by the user; listed first in the picker. */
  starredModels?: string[];
  onToggleStarModel?: (key: string) => void;
  /** Open Settings on the Voice tab (when the Whisper model needs downloading). */
  onOpenVoiceSettings?: () => void;
}

const modelKey = (m: ModelOption): string => `${m.provider}/${m.id}`;

const ChatFieldset: React.FC<ChatFieldsetProps> = ({
  selectedSessionIp,
  userAssistActive,
  onSendMessage,
  onToggleSettings,
  onToggleUserAssist,
  serverOffline,
  selectedSessionId,
  tasks = [],
  onActivateUserAssist,
  onDeactivateUserAssist,
  availableModels = [],
  selectedModel = '',
  onSelectModel,
  selectedThinkingLevel = '',
  onSelectThinkingLevel,
  availableEngines = [],
  selectedEngineName = '',
  selectedEngineVersion = '',
  onSelectEngine,
  starredModels = [],
  onToggleStarModel,
  onOpenVoiceSettings
}) => {
  const [message, setMessage] = useState('');
  const [modelMenuOpen, setModelMenuOpen] = useState(false);
  const [engineMenuOpen, setEngineMenuOpen] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const modelSelectorRef = useRef<HTMLDivElement>(null);
  const engineSelectorRef = useRef<HTMLDivElement>(null);
  // Backend build version, polled (it changes on every rebuild).
  const backendVersion = useBackendVersion();

  // Close model/engine dropdowns when clicking outside or pressing Escape
  useEffect(() => {
    if (!modelMenuOpen && !engineMenuOpen) return;
    const handleClickOutside = (e: MouseEvent) => {
      if (modelSelectorRef.current && !modelSelectorRef.current.contains(e.target as Node)) {
        setModelMenuOpen(false);
      }
      if (engineSelectorRef.current && !engineSelectorRef.current.contains(e.target as Node)) {
        setEngineMenuOpen(false);
      }
    };
    const handleEsc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setModelMenuOpen(false);
        setEngineMenuOpen(false);
      }
    };
    document.addEventListener('mousedown', handleClickOutside);
    document.addEventListener('keydown', handleEsc);
    return () => {
      document.removeEventListener('mousedown', handleClickOutside);
      document.removeEventListener('keydown', handleEsc);
    };
  }, [modelMenuOpen, engineMenuOpen]);

  // Voice input: the microphone is captured in the browser and transcribed
  // locally by whisper.cpp on the backend (CPU only, English only). Interim
  // text is shown in the field; every finished sentence is sent as its own
  // task at once (the execution engine decides what to do with each sentence,
  // in order). Settings → Voice can also play an audio file through this
  // exact pipeline to test voice input without a microphone.
  const [listening, setListening] = useState(false);
  const [voiceSupported] = useState(
    () =>
      typeof window !== 'undefined' &&
      Boolean(navigator.mediaDevices?.getUserMedia) &&
      Boolean(window.AudioContext || (window as any).webkitAudioContext),
  );
  const recorderRef = useRef<VoiceRecorder | null>(null);
  // Incremented on every start and on stop(): an async start that resumes
  // after an await sees the mismatch and stops instead of taking over.
  const voiceStartSeqRef = useRef(0);
  const committedRef = useRef('');
  const messageRef = useRef(message);
  messageRef.current = message;
  const onSendMessageRef = useRef(onSendMessage);
  onSendMessageRef.current = onSendMessage;
  const userAssistActiveRef = useRef(userAssistActive);
  userAssistActiveRef.current = userAssistActive;
  const onOpenVoiceSettingsRef = useRef(onOpenVoiceSettings);
  onOpenVoiceSettingsRef.current = onOpenVoiceSettings;

  const joinText = (a: string, b: string) => [a, b].filter(Boolean).join(' ').replace(/\s+/g, ' ').trim();

  const voiceCallbacks = (): VoiceRecorderCallbacks => ({
    onTranscript: (text: string) => {
      setMessage(joinText(committedRef.current, text));
      if (lastTestNameRef.current) updateVoiceTestState({ interim: text });
    },
    onUtterance: (text: string) => {
      const full = joinText(committedRef.current, text);
      if (!full) return;
      committedRef.current = '';
      setMessage('');
      if (lastTestNameRef.current) updateVoiceTestState({ interim: '', committed: full });
      void onSendMessageRef.current(full, userAssistActiveRef.current);
    },
    onError: (msg: string) => {
      alert('Local voice transcription failed: ' + msg);
    },
  });

  const ensureWhisperReady = async (): Promise<boolean> => {
    let status: WhisperStatus;
    try {
      status = await api.whisperStatus(getStoredToken());
    } catch (e) {
      alert(
        'Could not check the local Whisper engine: ' +
          (e instanceof Error ? e.message : String(e)) +
          '. Is the backend running?',
      );
      return false;
    }
    if (!status.engineReady) {
      alert(
        'The local Whisper engine is not installed in this backend build. Rebuild the backend image to enable voice input.',
      );
      return false;
    }
    const model = status.models.find((m) => m.id === status.selected);
    if (!model?.downloaded) {
      alert(`Whisper model "${status.selected}" is not downloaded yet. Download it in Settings → Voice first.`);
      onOpenVoiceSettingsRef.current?.();
      return false;
    }
    return true;
  };

  // Emulated microphone: the recorder decodes the file in the browser and
  // pushes it through the same speech gate as real microphone audio at
  // real-time pace — no AudioContext playback, MediaStream or autoplay
  // permission involved (so it works in every browser, including Firefox).
  // Name of the last emulated-mic test is kept after it ends so the final
  // sentence, which lands a few seconds later, still updates the Voice tab.
  const lastTestNameRef = useRef<string | null>(null);
  const testRef = useRef<{
    ticker: number | null;
    name: string;
    durationSec: number;
    startedAt: number;
  } | null>(null);

  const cleanupEmulatedMic = () => {
    const t = testRef.current;
    testRef.current = null;
    if (t && t.ticker !== null) window.clearInterval(t.ticker);
    setVoiceTestState({ running: false, name: null, interim: '' });
  };

  const stopListening = () => {
    voiceStartSeqRef.current++;
    cleanupEmulatedMic();
    const rec = recorderRef.current;
    recorderRef.current = null;
    setListening(false);
    rec?.stop();
  };

  const stopListeningRef = useRef(stopListening);
  stopListeningRef.current = stopListening;

  const startListening = async () => {
    if (recorderRef.current) return;
    lastTestNameRef.current = null;
    // The browser asks for the microphone here (once), before speech starts.
    // It only can on a secure page; and a block stored for this site is not
    // asked about again — both are said plainly instead of "denied".
    if (typeof window.isSecureContext !== 'undefined' && !window.isSecureContext) {
      alert('Voice input needs a secure page: open this app over HTTPS or from http://localhost (the browser gives microphone access to no other page).');
      return;
    }
    if (!navigator.mediaDevices?.getUserMedia) {
      alert('This browser cannot capture the microphone (getUserMedia is unavailable).');
      return;
    }

    // Firefox drops the click's user activation at the first `await`; an
    // AudioContext created after `await ensureWhisperReady()` would stay
    // suspended forever and the recorder would look stuck. Create (and
    // resume) it here, synchronously inside the click handler.
    let ctx: AudioContext;
    try {
      const AudioCtor = window.AudioContext || (window as any).webkitAudioContext;
      ctx = new AudioCtor();
      if (ctx.state === 'suspended') void ctx.resume().catch(() => {});
    } catch (e) {
      alert('Could not start audio capture: ' + (e instanceof Error ? e.message : String(e)));
      return;
    }

    const seq = ++voiceStartSeqRef.current;
    if (!(await ensureWhisperReady())) {
      void ctx.close().catch(() => {});
      return;
    }
    if (seq !== voiceStartSeqRef.current) {
      // Stop (or another start) happened while the status was being checked.
      void ctx.close().catch(() => {});
      return;
    }

    const rec = new VoiceRecorder(
      { apiBase: CONFIG.BACKEND_URL, token: getStoredToken(), audioContext: ctx },
      voiceCallbacks(),
    );
    recorderRef.current = rec;
    committedRef.current = messageRef.current ? messageRef.current.trim() : '';
    try {
      await rec.start();
    } catch (e) {
      if (recorderRef.current === rec) recorderRef.current = null;
      if (seq === voiceStartSeqRef.current) {
        const err = e as { name?: string; message?: string };
        const blocked = err?.name === 'NotAllowedError' || err?.name === 'SecurityError';
        const noDevice = err?.name === 'NotFoundError';
        alert(
          noDevice
            ? 'The browser finds no microphone on this machine (Linux browsers need PulseAudio/PipeWire and an input device): check about:support → Media, or use a browser on a machine that has a microphone.'
            : blocked
            ? 'Microphone access is blocked for this site and the browser will not ask again: click the permissions icon at the left of the address bar, allow the microphone, and reload.'
            : 'Microphone access failed: ' + (e instanceof Error ? e.message : String(e)),
        );
      }
      return;
    }
    if (seq !== voiceStartSeqRef.current || recorderRef.current !== rec) {
      // Stop was pressed while the microphone/context was starting.
      rec.stop();
      return;
    }
    setListening(true);
  };

  const startEmulatedMic = async (file: File) => {
    stopListening();
    const seq = ++voiceStartSeqRef.current;
    lastTestNameRef.current = file.name;
    setVoiceTestState({ running: false, name: null, elapsedSec: 0, durationSec: 0, interim: '', committed: '' });
    if (!(await ensureWhisperReady())) {
      if (seq === voiceStartSeqRef.current) lastTestNameRef.current = null;
      return;
    }
    if (seq !== voiceStartSeqRef.current) return;

    const rec = new VoiceRecorder(
      {
        apiBase: CONFIG.BACKEND_URL,
        token: getStoredToken(),
        file,
        // A file is known to carry audio: accept quieter material than the
        // microphone gate would, so a soft recording still gets transcribed.
        speechThreshold: 0.004,
      },
      {
        ...voiceCallbacks(),
        onPlaybackEnded: () => {
          const current = recorderRef.current;
          if (current !== rec) return;
          // All of the file has been fed into the buffer: stop listening and
          // transcribe/commit whatever is left as the final utterance.
          if (testRef.current) {
            if (testRef.current.ticker !== null) window.clearInterval(testRef.current.ticker);
            testRef.current = null;
          }
          recorderRef.current = null;
          setListening(false);
          updateVoiceTestState({ running: false, elapsedSec: rec.durationSec });
          void rec.flushAndStop();
        },
      },
    );
    recorderRef.current = rec;
    committedRef.current = messageRef.current ? messageRef.current.trim() : '';
    try {
      await rec.start();
    } catch (e) {
      if (recorderRef.current === rec) recorderRef.current = null;
      if (seq === voiceStartSeqRef.current) {
        lastTestNameRef.current = null;
        setVoiceTestState({ running: false, name: null });
        alert('Could not load the audio file: ' + (e instanceof Error ? e.message : String(e)));
      }
      return;
    }
    if (seq !== voiceStartSeqRef.current || recorderRef.current !== rec) {
      rec.stop();
      return;
    }
    setListening(true);
    const durationSec = rec.durationSec;
    const startedAt = performance.now();
    setVoiceTestState({
      running: true,
      name: file.name,
      elapsedSec: 0,
      durationSec,
      interim: '',
      committed: '',
    });
    const test = { ticker: null as number | null, name: file.name, durationSec, startedAt };
    testRef.current = test;
    test.ticker = window.setInterval(() => {
      if (testRef.current !== test) return;
      updateVoiceTestState({ elapsedSec: Math.min(durationSec, (performance.now() - startedAt) / 1000) });
    }, 250);
  };

  useEffect(() => {
    setVoiceTestHandlers({
      start: (file: File) => {
        void startEmulatedMic(file);
      },
      stop: () => stopListeningRef.current(),
    });
    return () => setVoiceTestHandlers(null);
  }, []);

  useEffect(
    () => () => {
      cleanupEmulatedMic();
      recorderRef.current?.stop();
      recorderRef.current = null;
    },
    [],
  );

  // Handle message submission
  const handleSubmit = async (e?: React.FormEvent) => {
    if (e) {
      e.preventDefault();
    }
    
    if (message.trim()) {
      // Only clear the message if sending was successful
      const wasSuccessful = await onSendMessage(message, userAssistActive);
      if (wasSuccessful) {
        committedRef.current = '';
        setMessage('');
      }
    }
  };

  // Function for smart scrolling based on task position
  const smartScrollToTask = (taskCardElement: HTMLElement, tasksContainerElement: HTMLElement) => {
    const taskCards = Array.from(tasksContainerElement.querySelectorAll('.task-card'));
    const taskIndex = taskCards.indexOf(taskCardElement);
    const totalTasks = taskCards.length;
    
    if (taskIndex === 0) {
      // First task - scroll to top
      tasksContainerElement.scrollTo({ top: 0, behavior: 'smooth' });
    } else if (taskIndex === totalTasks - 1) {
      // Last task - scroll to bottom
      tasksContainerElement.scrollTo({ top: tasksContainerElement.scrollHeight, behavior: 'smooth' });
    } else {
      // Middle task - scroll to center
      const taskRect = taskCardElement.getBoundingClientRect();
      const containerRect = tasksContainerElement.getBoundingClientRect();
      const containerCenter = containerRect.height / 2;
      const taskCenter = taskRect.top - containerRect.top + taskRect.height / 2;
      const scrollOffset = taskCenter - containerCenter;
      
      tasksContainerElement.scrollBy({ top: scrollOffset, behavior: 'smooth' });
    }
  };

  // Handle keyboard shortcuts
  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      handleSubmit();
    } else if (e.key === 'Escape' && userAssistActive) {
      e.preventDefault();
      onToggleUserAssist();
    } else if (e.ctrlKey && e.key === 'u') {
      e.preventDefault();
      
      if (userAssistActive) {
        // User-assist is active, deactivate it
        if (onDeactivateUserAssist) {
          onDeactivateUserAssist();
        }
      } else {
        // User-assist is not active, try to activate it for current session's in-progress task
        if (selectedSessionId && onActivateUserAssist) {
          const inProgressTask = tasks.find(task =>
            task.status === 'in-progress' && task.sessionId === selectedSessionId
          );
          
          if (inProgressTask) {
            // Scroll to the task before activating user-assist
            const taskCardElement = document.querySelector(`[data-task-id="${inProgressTask.id}"]`) as HTMLElement;
            const tasksContainerElement = document.getElementById('tasksContainer') as HTMLElement;
            
            if (tasksContainerElement && taskCardElement) {
              // Smart scroll based on task position
              smartScrollToTask(taskCardElement, tasksContainerElement);
              
              // Show tasks section if it's not visible
              const tasksSectionElement = document.getElementById('tasksSection');
              if (tasksSectionElement) {
                tasksSectionElement.classList.add('visible');
              }
              
              // Activate user-assist after a small delay to allow scrolling to complete
              setTimeout(() => {
                onActivateUserAssist(inProgressTask.id);
              }, 300);
            } else {
              // Fallback if elements not found
              onActivateUserAssist(inProgressTask.id);
            }
          }
        }
      }
    } else if (e.ctrlKey && (e.key === 'l' || e.key === 'L')) {
      e.preventDefault();
      setMessage('');
    }
  };

  // Focus textarea when user-assist is activated
  useEffect(() => {
    if (userAssistActive && textareaRef.current) {
      textareaRef.current.focus();
    }
  }, [userAssistActive]);

  return (
    <fieldset
      id="chatFieldset"
      className={`chat-fieldset ${serverOffline ? 'server-offline' : ''} ${userAssistActive ? 'user-assist-active' : ''}`}
    >
      <legend>
        Chat
        {userAssistActive && (
          <span className="chat-assist-badge" id="chatAssistBadge">
            User Assist
          </span>
        )}
      </legend>
      
      {/* Chat header with settings button and session IP */}
      <div className="chat-header">
        <button
          className="settings-button"
          id="settingsBtn"
          onClick={onToggleSettings}
        >
          Settings
        </button>
        
        <div
          id="selectedSessionIp"
          className="selected-session-ip"
          style={{ display: selectedSessionIp ? 'block' : 'none' }}
        >
          Session: <span id="selectedIpText">{selectedSessionIp}</span>
        </div>

        {/* Build versions: this frontend, and below it the backend's */}
        <BuildVersions backend={backendVersion} />
      </div>

      {/* Execution engine + model selectors positioned below Settings and Session */}
      <div className="chat-selectors">
        {/* Execution engine selector, placed left of the model selector */}
        <div className="engine-selector-wrapper" ref={engineSelectorRef}>
          <button
            type="button"
            className="model-selector-button engine-selector-button"
            id="executionEngineSelectorBtn"
            onClick={() => setEngineMenuOpen(prev => !prev)}
            title={
              selectedEngineName
                ? `Selected execution engine: ${selectedEngineName} v${selectedEngineVersion}`
                : 'Select execution engine'
            }
          >
            <span className="model-selector-label">
              {selectedEngineName
                ? `${selectedEngineName} · v${selectedEngineVersion}`
                : 'Engine'}
            </span>
            <span className="model-selector-caret">{engineMenuOpen ? '▲' : '▼'}</span>
          </button>

          {engineMenuOpen && (
            <div className="model-dropdown-menu engine-dropdown-menu" role="listbox" aria-label="Available execution engines">
              <div className="model-dropdown-list">
                {availableEngines.length === 0 ? (
                  <div className="model-dropdown-empty">No engines available</div>
                ) : (
                  availableEngines.map(engine => {
                    const isSelected =
                      engine.name === selectedEngineName &&
                      (!selectedEngineVersion || engine.version === selectedEngineVersion);
                    return (
                      <button
                        key={`${engine.name}:${engine.version}`}
                        type="button"
                        role="option"
                        aria-selected={isSelected}
                        className={`model-dropdown-item ${isSelected ? 'selected' : ''}`}
                        title={engine.description || `${engine.name} v${engine.version}`}
                        onClick={() => {
                          if (onSelectEngine) {
                            onSelectEngine(engine.name, engine.version);
                          }
                          setEngineMenuOpen(false);
                        }}
                      >
                        <span className="model-item-main">
                          <span className="model-item-name">{engine.name}</span>
                          <span className="model-item-provider">v{engine.version}</span>
                        </span>
                      </button>
                    );
                  })
                )}
              </div>
            </div>
          )}
        </div>

        {/* Model selector */}
        <div className="model-selector-wrapper" ref={modelSelectorRef}>
        {(() => {
          const currentModelObj = availableModels.find(m => m.id === selectedModel);
          const thinkingLevels = currentModelObj?.thinkingLevels || [];
          // Starred models always come first; then models with credentials,
          // then free models (Array.prototype.sort is stable).
          const starredSet = new Set(starredModels);
          const sortedModels = [...availableModels].sort(
            (a, b) =>
              Number(starredSet.has(modelKey(b))) - Number(starredSet.has(modelKey(a))) ||
              Number(b.hasCredentials) - Number(a.hasCredentials) ||
              Number(b.free ?? false) - Number(a.free ?? false)
          );
          const activeThinkingLevel =
            selectedThinkingLevel ||
            currentModelObj?.defaultThinkingLevel ||
            thinkingLevels[0] ||
            '';

          return (
            <>
              <button
                type="button"
                className="model-selector-button"
                id="modelSelectorBtn"
                onClick={() => setModelMenuOpen(prev => !prev)}
                title={
                  selectedModel
                    ? `Selected model: ${selectedModel}${activeThinkingLevel ? ` (${activeThinkingLevel})` : ''}`
                    : 'Select model'
                }
              >
                <span className="model-selector-label">
                  {selectedModel
                    ? `${selectedModel}${activeThinkingLevel ? ` · ${activeThinkingLevel}` : ''}`
                    : 'Model'}
                </span>
                {currentModelObj?.free && <span className="model-free-badge">FREE</span>}
                <span className="model-selector-caret">{modelMenuOpen ? '▲' : '▼'}</span>
              </button>

              {modelMenuOpen && (
                <div className="model-dropdown-menu" role="listbox" aria-label="Available models">
                  <div className="model-dropdown-list">
                    {availableModels.length === 0 ? (
                      <div className="model-dropdown-empty">No models available</div>
                    ) : (
                      sortedModels.map(m => {
                          const isSelected = m.id === selectedModel;
                          const starred = starredSet.has(modelKey(m));
                          return (
                            <button
                              key={`${m.provider}:${m.id}`}
                              type="button"
                              role="option"
                              aria-selected={isSelected}
                              disabled={!m.hasCredentials}
                              className={`model-dropdown-item ${isSelected ? 'selected' : ''} ${!m.hasCredentials ? 'no-creds' : ''} ${starred ? 'starred' : ''}`}
                              title={
                                m.hasCredentials
                                  ? `${m.provider} / ${m.id}`
                                  : `No API credentials configured for ${m.provider}`
                              }
                              onClick={() => {
                                if (!m.hasCredentials) return;
                                if (onSelectModel) {
                                  onSelectModel(m.id, m.provider);
                                }
                                if (!m.thinkingLevels || m.thinkingLevels.length === 0) {
                                  setModelMenuOpen(false);
                                }
                              }}
                            >
                              <span
                                role="button"
                                tabIndex={0}
                                className={`model-star-btn ${starred ? 'active' : ''}`}
                                aria-pressed={starred}
                                aria-label={starred ? `Unstar ${m.id}` : `Star ${m.id}`}
                                title={starred ? 'Remove from favorites' : 'Add to favorites (always at the top)'}
                                onClick={e => {
                                  // The row is itself a button: toggling the star must not select the model.
                                  e.stopPropagation();
                                  if (onToggleStarModel) onToggleStarModel(modelKey(m));
                                }}
                                onKeyDown={e => {
                                  if (e.key === 'Enter' || e.key === ' ') {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    if (onToggleStarModel) onToggleStarModel(modelKey(m));
                                  }
                                }}
                              >
                                <svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">
                                  <path d="M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" />
                                </svg>
                              </span>
                              <span className="model-item-main">
                                <span className="model-item-name">{m.id}</span>
                                <span className="model-item-provider">{m.provider}</span>
                              </span>
                              {m.free && <span className="model-free-badge">FREE</span>}
                              {!m.hasCredentials && (
                                <span className="model-no-creds-badge">no creds</span>
                              )}
                            </button>
                          );
                        })
                    )}
                  </div>

                  {thinkingLevels.length > 0 && (
                    <div className="model-thinking-bar">
                      <span className="model-thinking-label">Thinking</span>
                      <div className="model-thinking-buttons">
                        {thinkingLevels.map(level => (
                          <button
                            key={level}
                            type="button"
                            className={`model-thinking-btn ${activeThinkingLevel === level ? 'active' : ''}`}
                            onClick={() => {
                              if (onSelectThinkingLevel) {
                                onSelectThinkingLevel(level);
                              }
                              setModelMenuOpen(false);
                            }}
                          >
                            {level}
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </>
          );
        })()}
        </div>
      </div>
      
      {/* Message textarea */}
      <textarea
        ref={textareaRef}
        id="llmChatInput"
        className={`dark-textarea ${userAssistActive ? 'user-assist-active' : ''}`}
        placeholder="Type a message..."
        spellCheck="false"
        autoCorrect="off"
        autoCapitalize="off"
        autoComplete="off"
        style={{ userSelect: 'none' }}
        value={message}
        onChange={(e) => setMessage(e.target.value)}
        onKeyDown={handleKeyDown}
      />
      
      {/* Voice input and Send, side by side: the microphone sits left of Send */}
      <div className={`chat-send-row ${userAssistActive ? 'user-assist-active' : ''}`}>
      {/* Voice input: speak instead of type (left of Send) */}
        {voiceSupported && (
        <button
          type="button"
          className={`control-button mic-button ${listening ? 'is-listening' : ''} ${userAssistActive ? 'user-assist-active' : ''}`}
          id="llmMicButton"
          onClick={listening ? stopListening : startListening}
          title={listening ? 'Stop listening' : 'Speak (local Whisper, English): each finished sentence is sent as a task while you talk'}
          aria-pressed={listening}
          aria-label={listening ? 'Stop listening' : 'Speak'}
        >
          {listening ? (
            <span className="mic-dot" aria-hidden="true" />
          ) : (
            <svg className="mic-icon" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true" fill="none">
              <rect x="5.5" y="1.5" width="5" height="8" rx="2.5" stroke="currentColor" strokeWidth="1.4" />
              <path
                d="M3 7.5v.5a5 5 0 0 0 10 0v-.5M8 13v2M5.5 15h5"
                stroke="currentColor"
                strokeWidth="1.4"
                strokeLinecap="round"
              />
            </svg>
          )}
        </button>
        )}

      {/* Send button */}
        <button
          className={`control-button ${userAssistActive ? 'user-assist-active' : ''}`}
        id="llmSendButton"
          onClick={() => handleSubmit()}
        >
          Send
        </button>
      </div>
    </fieldset>
  );
};

export default ChatFieldset;
