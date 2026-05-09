/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

import { ipcBridge } from '@/common';
import { uuid } from '@/common/utils';
import AgentModeSelector from '@/renderer/components/agent/AgentModeSelector';
import ContextUsageIndicator from '@/renderer/components/agent/ContextUsageIndicator';
import CommandQueuePanel from '@/renderer/components/chat/CommandQueuePanel';
import SendBox from '@/renderer/components/chat/sendbox';
import ThoughtDisplay from '@/renderer/components/chat/ThoughtDisplay';
import FileAttachButton from '@/renderer/components/media/FileAttachButton';
import FilePreview from '@/renderer/components/media/FilePreview';
import HorizontalFileList from '@/renderer/components/media/HorizontalFileList';
import { useAutoTitle } from '@/renderer/hooks/chat/useAutoTitle';
import { getSendBoxDraftHook, type FileOrFolderItem } from '@/renderer/hooks/chat/useSendBoxDraft';
import { createSetUploadFile, useSendBoxFiles } from '@/renderer/hooks/chat/useSendBoxFiles';
import { useSlashCommands } from '@/renderer/hooks/chat/useSlashCommands';
import { useOpenFileSelector } from '@/renderer/hooks/file/useOpenFileSelector';
import { useLatestRef } from '@/renderer/hooks/ui/useLatestRef';
import { useTTS } from '@/renderer/hooks/system/useTTS';
import { useAddOrUpdateMessage, useRemoveMessageByMsgId, useMessageList } from '@/renderer/pages/conversation/Messages/hooks';
import { assertBridgeSuccess } from '@/renderer/pages/conversation/platforms/assertBridgeSuccess';
import {
  shouldEnqueueConversationCommand,
  useConversationCommandQueue,
  type ConversationCommandQueueItem,
} from '@/renderer/pages/conversation/platforms/useConversationCommandQueue';
import { usePreviewContext } from '@/renderer/pages/conversation/Preview';
import { allSupportedExts } from '@/renderer/services/FileService';
import { iconColors } from '@/renderer/styles/colors';
import { emitter, useAddEventListener } from '@/renderer/utils/emitter';
import { mergeFileSelectionItems } from '@/renderer/utils/file/fileSelection';
import { buildDisplayMessage, collectSelectedFiles } from '@/renderer/utils/file/messageFiles';
import { mergeWithCapabilities, type AgentModeOption } from '@/renderer/utils/model/agentModes';
import { getModelContextLimit } from '@/renderer/utils/model/modelContextLimits';
import { getLastAssistantText } from '@/renderer/utils/chat/getLastAssistantText';
import { ConfigStorage } from '@/common/config/storage';
import { Message, Tag, Tooltip } from '@arco-design/web-react';
import { Shield } from '@icon-park/react';
import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useAionrsMessage } from './useAionrsMessage';
import type { AionrsModelSelection } from './useAionrsModelSelection';

const SPEECH_TO_TEXT_CONFIG_CHANGED_EVENT = 'aionui:speech-to-text-config-changed';

const updateVoiceConfig = async (patch: Record<string, boolean>) => {
  const current = await ConfigStorage.get('tools.speechToText');
  const next = { ...current, ...patch };
  await ConfigStorage.set('tools.speechToText', next as Parameters<typeof ConfigStorage.set>[1]);
  window.dispatchEvent(new Event(SPEECH_TO_TEXT_CONFIG_CHANGED_EVENT));
  return next;
};

type VoiceFeatureKey = 'vadEnabled' | 'ttsEnabled' | 'continuousMode' | 'autoSend';

const VoiceStatusBar: React.FC<{
  vadEnabled: boolean;
  ttsEnabled: boolean;
  continuousMode: boolean;
  autoSendEnabled: boolean;
  onToggle: (key: VoiceFeatureKey) => void;
}> = ({ vadEnabled, ttsEnabled, continuousMode, autoSendEnabled, onToggle }) => {
  const active = vadEnabled || ttsEnabled || continuousMode || autoSendEnabled;
  if (!active) return null;

  const pills: { key: VoiceFeatureKey; label: string; on: boolean }[] = [
    { key: 'ttsEnabled', label: 'TTS', on: ttsEnabled },
    { key: 'vadEnabled', label: 'VAD', on: vadEnabled },
    { key: 'continuousMode', label: '🔄 Contínuo', on: continuousMode },
    { key: 'autoSend', label: '⚡ Auto-envio', on: autoSendEnabled },
  ];

  return (
    <div className='flex items-center gap-6px mb-8px flex-wrap'>
      {pills.map(({ key, label, on }) => (
        <Tooltip key={key} mini content={on ? `Desativar ${label}` : `Ativar ${label}`}>
          <span
            onClick={() => onToggle(key)}
            className={`inline-flex items-center px-8px py-2px rd-full text-11px cursor-pointer select-none transition-colors ${
              on
                ? 'bg-primary-6 text-white'
                : 'bg-fill-2 text-t-tertiary b-1 b-solid b-border-2'
            }`}
          >
            {label}
          </span>
        </Tooltip>
      ))}
    </div>
  );
};

const useAionrsSendBoxDraft = getSendBoxDraftHook('aionrs', {
  _type: 'aionrs',
  atPath: [],
  content: '',
  uploadFile: [],
});

const EMPTY_AT_PATH: Array<string | FileOrFolderItem> = [];
const EMPTY_UPLOAD_FILES: string[] = [];

const useSendBoxDraft = (conversation_id: string) => {
  const { data, mutate } = useAionrsSendBoxDraft(conversation_id);

  const atPath = data?.atPath ?? EMPTY_AT_PATH;
  const uploadFile = data?.uploadFile ?? EMPTY_UPLOAD_FILES;
  const content = data?.content ?? '';

  const setAtPath = useCallback(
    (nextAtPath: Array<string | FileOrFolderItem>) => {
      mutate((prev) => ({ ...prev, atPath: nextAtPath }));
    },
    [data, mutate]
  );

  const setUploadFile = createSetUploadFile(mutate, data);

  const setContent = useCallback(
    (nextContent: string) => {
      mutate((prev) => ({ ...prev, content: nextContent }));
    },
    [data, mutate]
  );

  return {
    atPath,
    uploadFile,
    setAtPath,
    setUploadFile,
    content,
    setContent,
  };
};

const AionrsSendBox: React.FC<{
  conversation_id: string;
  modelSelection: AionrsModelSelection;
  teamId?: string;
  agentSlotId?: string;
  sessionMode?: string;
}> = ({ conversation_id, modelSelection, teamId, agentSlotId, sessionMode }) => {
  const [workspacePath, setWorkspacePath] = useState('');
  const [dynamicModes, setDynamicModes] = useState<AgentModeOption[]>([]);
  const { t } = useTranslation();
  const { checkAndUpdateTitle } = useAutoTitle();
  const { currentModel, getDisplayModelName } = modelSelection;

  const { thought, running, hasHydratedRunningState, tokenUsage, setActiveMsgId, setWaitingResponse, resetState } =
    useAionrsMessage(conversation_id, {
      onConfigChanged: (capabilities) => {
        const modes = (capabilities as { modes?: string[] })?.modes;
        if (modes && modes.length > 0) {
          setDynamicModes(mergeWithCapabilities('aionrs', modes));
        }
      },
    });

  const { atPath, uploadFile, setAtPath, setUploadFile, content, setContent } = useSendBoxDraft(conversation_id);

  // TTS: speak AI responses aloud
  const tts = useTTS();
  const messageList = useMessageList();
  const prevRunningRef = useRef(running);
  const prevTtsStatusRef = useRef(tts.status);
  const [autoSendEnabled, setAutoSendEnabled] = useState(false);
  const [ttsEnabled, setTtsEnabled] = useState(false);
  const [vadEnabled, setVadEnabled] = useState(false);
  const [continuousMode, setContinuousMode] = useState(false);

  // Declare isBusy early so all hooks below can reference it safely
  const isBusy = running;

  const syncVoiceConfig = useCallback(() => {
    ConfigStorage.get('tools.speechToText')
      .then((config) => {
        setAutoSendEnabled(Boolean(config?.autoSend));
        setTtsEnabled(Boolean(config?.ttsEnabled));
        setVadEnabled(Boolean(config?.vadEnabled));
        setContinuousMode(Boolean(config?.continuousMode));
      })
      .catch(() => {});
  }, []);

  // Load voice feature settings from STT config
  useEffect(() => {
    syncVoiceConfig();
    const handler = () => syncVoiceConfig();
    window.addEventListener(SPEECH_TO_TEXT_CONFIG_CHANGED_EVENT, handler);
    return () => window.removeEventListener(SPEECH_TO_TEXT_CONFIG_CHANGED_EVENT, handler);
  }, [syncVoiceConfig]);

  // Speak last AI response when stream finishes
  useEffect(() => {
    const wasRunning = prevRunningRef.current;
    prevRunningRef.current = running;

    // Transition: running → idle → speak last assistant message
    if (wasRunning && !running && ttsEnabled) {
      const lastText = getLastAssistantText(messageList, false);
      if (lastText) {
        void tts.speak(lastText);
      }
    }
  }, [running, ttsEnabled, messageList, tts]);

  // Continuous mode: when TTS finishes playing → auto-start mic
  useEffect(() => {
    const prev = prevTtsStatusRef.current;
    prevTtsStatusRef.current = tts.status;
    if (continuousMode && prev === 'playing' && tts.status === 'idle' && !isBusy) {
      emitter.emit('speech.autostart');
    }
  }, [tts.status, continuousMode, isBusy]);

  useEffect(() => {
    void ipcBridge.conversation.get.invoke({ id: conversation_id }).then((res) => {
      if (!res?.extra?.workspace) return;
      setWorkspacePath(res.extra.workspace);
    });
  }, [conversation_id]);

  const slashCommands = useSlashCommands(conversation_id);

  const addOrUpdateMessage = useAddOrUpdateMessage();
  const removeMessageByMsgId = useRemoveMessageByMsgId();
  const { setSendBoxHandler } = usePreviewContext();

  const setContentRef = useLatestRef(setContent);
  const atPathRef = useLatestRef(atPath);

  // Register handler for adding text from preview panel to sendbox
  useEffect(() => {
    const handler = (text: string) => {
      const newContent = content ? `${content}\n${text}` : text;
      setContentRef.current(newContent);
    };
    setSendBoxHandler(handler);
  }, [setSendBoxHandler, content]);

  // Listen for sendbox.fill event to populate input from external sources
  useAddEventListener(
    'sendbox.fill',
    (text: string) => {
      setContentRef.current(text);
    },
    []
  );

  // Shared file handling logic
  const { handleFilesAdded, clearFiles } = useSendBoxFiles({
    atPath,
    uploadFile,
    setAtPath,
    setUploadFile,
  });

  const executeCommand = useCallback(
    async ({ input, files }: Pick<ConversationCommandQueueItem, 'input' | 'files'>) => {
      if (!currentModel?.useModel) {
        Message.warning(t('conversation.chat.noModelSelected'));
        throw new Error('No model selected');
      }

      const msg_id = uuid();
      setActiveMsgId(msg_id);
      setWaitingResponse(true);

      const displayMessage = buildDisplayMessage(input, files, workspacePath);
      if (!teamId) {
        addOrUpdateMessage(
          {
            id: msg_id,
            type: 'text',
            position: 'right',
            conversation_id,
            content: {
              content: displayMessage,
            },
            createdAt: Date.now(),
          },
          true
        );
      }

      try {
        void checkAndUpdateTitle(conversation_id, input);
        if (teamId) {
          if (agentSlotId) {
            const result = await ipcBridge.team.sendMessageToAgent.invoke({
              teamId,
              slotId: agentSlotId,
              content: displayMessage,
              files,
            });
            const maybeError = result as unknown as { __bridgeError?: boolean; message?: string };
            if (maybeError.__bridgeError) {
              throw new Error(maybeError.message || 'Failed to send message to agent');
            }
          } else {
            const result = await ipcBridge.team.sendMessage.invoke({ teamId, content: displayMessage, files });
            const maybeError = result as unknown as { __bridgeError?: boolean; message?: string };
            if (maybeError.__bridgeError) {
              throw new Error(maybeError.message || 'Failed to send message to team');
            }
          }
        } else {
          const result = await ipcBridge.conversation.sendMessage.invoke({
            input: displayMessage,
            msg_id,
            conversation_id,
            files,
          });
          assertBridgeSuccess(result, 'Failed to send message to Aion CLI');
        }
        emitter.emit('chat.history.refresh');
        if (files.length > 0) {
          emitter.emit('aionrs.workspace.refresh');
        }
      } catch (error) {
        removeMessageByMsgId(msg_id);
        throw error;
      }
    },
    [
      addOrUpdateMessage,
      agentSlotId,
      checkAndUpdateTitle,
      conversation_id,
      currentModel?.useModel,
      setActiveMsgId,
      removeMessageByMsgId,
      setWaitingResponse,
      teamId,
      workspacePath,
    ]
  );

  const {
    items: queuedCommands,
    isPaused: isQueuePaused,
    isInteractionLocked: isQueueInteractionLocked,
    hasPendingCommands,
    enqueue,
    remove,
    clear,
    reorder,
    pause,
    resume,
    lockInteraction,
    unlockInteraction,
    resetActiveExecution,
  } = useConversationCommandQueue({
    conversationId: conversation_id,
    enabled: true,
    isBusy,
    isHydrated: hasHydratedRunningState,
    onExecute: executeCommand,
  });

  // Handle initial message from Guid page
  useEffect(() => {
    if (!conversation_id) return;

    const storageKey = `aionrs_initial_message_${conversation_id}`;
    const processedKey = `aionrs_initial_processed_${conversation_id}`;

    const processInitialMessage = async () => {
      if (sessionStorage.getItem(processedKey)) return;
      const storedMessage = sessionStorage.getItem(storageKey);
      if (!storedMessage) return;

      sessionStorage.setItem(processedKey, '1');
      sessionStorage.removeItem(storageKey);

      try {
        const { input, files: initialFiles } = JSON.parse(storedMessage);
        await executeCommand({ input, files: initialFiles || [] });
      } catch (error) {
        console.error('[AionrsSendBox] Failed to send initial message:', error);
        sessionStorage.removeItem(processedKey);
      }
    };

    void processInitialMessage();
  }, [conversation_id, executeCommand]);

  const handleVoiceFeatureToggle = useCallback(async (key: VoiceFeatureKey) => {
    const current = await ConfigStorage.get('tools.speechToText');
    const currentVal = Boolean((current as Record<string, unknown>)?.[key]);
    await updateVoiceConfig({ [key]: !currentVal });
    const label = { vadEnabled: 'VAD', ttsEnabled: 'TTS', continuousMode: 'Modo Contínuo', autoSend: 'Auto-envio' }[key];
    Message.info(`${label} ${!currentVal ? 'ativado' : 'desativado'}`);
  }, []);

  const voiceCommandMap = useRef<Record<string, () => Promise<void>>>({});
  useEffect(() => {
    voiceCommandMap.current = {
      '/vad on': async () => { await updateVoiceConfig({ vadEnabled: true }); Message.info('VAD ativado'); },
      '/vad off': async () => { await updateVoiceConfig({ vadEnabled: false }); Message.info('VAD desativado'); },
      '/vad ativar': async () => { await updateVoiceConfig({ vadEnabled: true }); Message.info('VAD ativado'); },
      '/vad desativar': async () => { await updateVoiceConfig({ vadEnabled: false }); Message.info('VAD desativado'); },
      '/tts on': async () => { await updateVoiceConfig({ ttsEnabled: true }); Message.info('TTS ativado'); },
      '/tts off': async () => { await updateVoiceConfig({ ttsEnabled: false }); Message.info('TTS desativado'); },
      '/tts ativar': async () => { await updateVoiceConfig({ ttsEnabled: true }); Message.info('TTS ativado'); },
      '/tts desativar': async () => { await updateVoiceConfig({ ttsEnabled: false }); Message.info('TTS desativado'); },
      '/voice on': async () => { await updateVoiceConfig({ continuousMode: true }); Message.info('Modo Contínuo ativado'); },
      '/voice off': async () => { await updateVoiceConfig({ continuousMode: false }); Message.info('Modo Contínuo desativado'); },
      '/continuo on': async () => { await updateVoiceConfig({ continuousMode: true }); Message.info('Modo Contínuo ativado'); },
      '/continuo off': async () => { await updateVoiceConfig({ continuousMode: false }); Message.info('Modo Contínuo desativado'); },
      '/autosend on': async () => { await updateVoiceConfig({ autoSend: true }); Message.info('Auto-envio ativado'); },
      '/autosend off': async () => { await updateVoiceConfig({ autoSend: false }); Message.info('Auto-envio desativado'); },
      '/listen': async () => { emitter.emit('speech.autostart'); },
      '/escutar': async () => { emitter.emit('speech.autostart'); },
    };
  }, []);

  const onSendHandler = async (message: string) => {
    const cmd = message.trim().toLowerCase();
    const voiceHandler = voiceCommandMap.current[cmd];
    if (voiceHandler) {
      await voiceHandler();
      return;
    }

    if (!teamId && isBusy) {
      Message.warning(t('messages.conversationInProgress'));
      return;
    }

    const filesToSend = collectSelectedFiles(uploadFile, atPath);
    clearFiles();
    emitter.emit('aionrs.selected.file.clear');

    if (
      shouldEnqueueConversationCommand({
        enabled: true,
        isBusy,
        hasPendingCommands,
      })
    ) {
      enqueue({ input: message, files: filesToSend });
      return;
    }

    await executeCommand({ input: message, files: filesToSend });
  };

  const handleEditQueuedCommand = useCallback(
    (item: ConversationCommandQueueItem) => {
      remove(item.id);
      setContent(item.input);
      setUploadFile(Array.from(new Set(item.files)));
      setAtPath([]);
      emitter.emit('aionrs.selected.file.clear');
    },
    [remove, setAtPath, setContent, setUploadFile]
  );

  const appendSelectedFiles = useCallback(
    (files: string[]) => {
      setUploadFile((prev) => [...prev, ...files]);
    },
    [setUploadFile]
  );
  const { openFileSelector, onSlashBuiltinCommand } = useOpenFileSelector({
    onFilesSelected: appendSelectedFiles,
  });

  useAddEventListener('aionrs.selected.file', setAtPath);
  useAddEventListener('aionrs.selected.file.append', (selectedItems: Array<string | FileOrFolderItem>) => {
    const merged = mergeFileSelectionItems(atPathRef.current, selectedItems);
    if (merged !== atPathRef.current) {
      setAtPath(merged as Array<string | FileOrFolderItem>);
    }
  });

  // Stop conversation handler
  const handleStop = async (): Promise<void> => {
    try {
      await ipcBridge.conversation.stop.invoke({ conversation_id });
    } finally {
      resetState();
      resetActiveExecution('stop');
    }
  };

  return (
    <div className='max-w-800px w-full mx-auto flex flex-col mt-auto mb-16px'>
      <CommandQueuePanel
        items={queuedCommands}
        paused={isQueuePaused}
        interactionLocked={isQueueInteractionLocked}
        onPause={pause}
        onResume={resume}
        onInteractionLock={lockInteraction}
        onInteractionUnlock={unlockInteraction}
        onEdit={handleEditQueuedCommand}
        onReorder={reorder}
        onRemove={remove}
        onClear={clear}
      />
      <ThoughtDisplay thought={thought} running={running} onStop={handleStop} />

      <VoiceStatusBar
        vadEnabled={vadEnabled}
        ttsEnabled={ttsEnabled}
        continuousMode={continuousMode}
        autoSendEnabled={autoSendEnabled}
        onToggle={handleVoiceFeatureToggle}
      />

      <SendBox
        value={content}
        onChange={setContent}
        selectedWorkspaceItems={atPath}
        onSelectedWorkspaceItemsChange={(items) => {
          emitter.emit('aionrs.selected.file', items);
          setAtPath(items);
        }}
        loading={isBusy}
        disabled={!currentModel?.useModel}
        placeholder={
          currentModel?.useModel
            ? t('conversation.chat.sendMessageTo', { model: getDisplayModelName(currentModel.useModel) })
            : t('conversation.chat.noModelSelected')
        }
        onStop={handleStop}
        className='z-10'
        onFilesAdded={handleFilesAdded}
        hasPendingAttachments={uploadFile.length > 0 || atPath.length > 0}
        supportedExts={allSupportedExts}
        defaultMultiLine={true}
        lockMultiLine={true}
        tools={
          <div className='flex items-center gap-4px'>
            <FileAttachButton openFileSelector={openFileSelector} onLocalFilesAdded={handleFilesAdded} />
            <AgentModeSelector
              backend='aionrs'
              conversationId={conversation_id}
              compact
              initialMode={sessionMode}
              dynamicModes={dynamicModes}
              compactLeadingIcon={<Shield theme='outline' size='14' fill={iconColors.secondary} />}
              modeLabelFormatter={(mode) => t(`agentMode.${mode.value}`, { defaultValue: mode.label })}
              compactLabelPrefix={t('agentMode.permission')}
              hideCompactLabelPrefixOnMobile
            />
          </div>
        }
        sendButtonPrefix={
          <ContextUsageIndicator
            tokenUsage={tokenUsage}
            contextLimit={getModelContextLimit(currentModel?.useModel)}
            size={24}
          />
        }
        prefix={
          <>
            {uploadFile.length > 0 && (
              <HorizontalFileList>
                {uploadFile.map((path) => (
                  <FilePreview
                    key={path}
                    path={path}
                    onRemove={() => setUploadFile(uploadFile.filter((v) => v !== path))}
                  />
                ))}
              </HorizontalFileList>
            )}
            {atPath.some((item) => (typeof item === 'string' ? false : !item.isFile)) && (
              <div className='flex flex-wrap items-center gap-8px mb-8px'>
                {atPath.map((item) => {
                  if (typeof item === 'string') return null;
                  if (!item.isFile) {
                    return (
                      <Tag
                        key={item.path}
                        color='blue'
                        closable
                        onClose={() => {
                          const newAtPath = atPath.filter((v) => (typeof v === 'string' ? true : v.path !== item.path));
                          emitter.emit('aionrs.selected.file', newAtPath);
                          setAtPath(newAtPath);
                        }}
                      >
                        {item.name}
                      </Tag>
                    );
                  }
                  return null;
                })}
              </div>
            )}
          </>
        }
        onSend={onSendHandler}
        slashCommands={slashCommands}
        onSlashBuiltinCommand={onSlashBuiltinCommand}
        allowSendWhileLoading
        autoSendOnTranscript={autoSendEnabled}
        onSpeechRecordingStart={tts.cancel}
      />
    </div>
  );
};

export default AionrsSendBox;
