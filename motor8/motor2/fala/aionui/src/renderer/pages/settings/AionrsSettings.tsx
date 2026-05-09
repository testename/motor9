/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

import React, { useEffect, useState } from 'react';
import { ipcBridge } from '@/common';
import { Tag, Typography } from '@arco-design/web-react';
import { useTranslation } from 'react-i18next';
import SettingsPageWrapper from './components/SettingsPageWrapper';

type AionrsAgentInfo = {
  available: boolean;
  version?: string;
  path?: string;
  engine?: 'aion-claw' | 'aionrs';
};

function deriveEngine(path?: string): 'aion-claw' | 'aionrs' | undefined {
  if (!path) return undefined;
  return path.includes('aion-claw') ? 'aion-claw' : 'aionrs';
}

const AionrsSettings: React.FC = () => {
  const { t } = useTranslation();
  const [agentInfo, setAgentInfo] = useState<AionrsAgentInfo | null>(null);

  useEffect(() => {
    void ipcBridge.acpConversation.getAvailableAgents.invoke().then((result) => {
      if (result.success) {
        const agent = result.data.find((a) => a.backend === 'aionrs');
        if (agent) {
          const path = agent.cliPath;
          setAgentInfo({ available: true, path, engine: deriveEngine(path) });
        } else {
          setAgentInfo({ available: false });
        }
      }
    });
  }, []);

  return (
    <SettingsPageWrapper>
      <div className='flex flex-col gap-16px'>
        <Typography.Title heading={5} className='!mb-0'>
          Aion CLI
        </Typography.Title>

        {/* Status */}
        <div className='flex flex-col gap-8px p-16px rd-12px bg-aou-1'>
          <div className='flex items-center gap-8px'>
            <Typography.Text className='text-14px font-medium'>
              {t('common.status', { defaultValue: 'Status' })}
            </Typography.Text>
            <Tag color={agentInfo?.available ? 'green' : 'red'} size='small'>
              {agentInfo?.available
                ? t('settings.aionrs.available', { defaultValue: 'Available' })
                : t('settings.aionrs.notFound', { defaultValue: 'Not Found' })}
            </Tag>
            {agentInfo?.engine && (
              <Tag color={agentInfo.engine === 'aion-claw' ? 'arcoblue' : 'gray'} size='small'>
                {agentInfo.engine === 'aion-claw' ? 'aion-claw (open-source)' : 'aionrs (legacy)'}
              </Tag>
            )}
          </div>
          {agentInfo?.path && (
            <Typography.Text type='secondary' className='text-12px break-all'>
              {t('settings.aionrs.path', { defaultValue: 'Path' })}: {agentInfo.path}
            </Typography.Text>
          )}
        </div>

        {/* Info */}
        <Typography.Text type='secondary' className='text-12px'>
          {t('settings.aionrs.providerNote', {
            defaultValue:
              'Provider and API key settings are managed in the Models page. Aion CLI supports: Anthropic, OpenAI, AWS Bedrock.',
          })}
        </Typography.Text>
      </div>
    </SettingsPageWrapper>
  );
};

export default AionrsSettings;
