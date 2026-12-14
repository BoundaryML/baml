'use client';

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@baml/ui/dialog';
import { useAtom } from 'jotai';
import type React from 'react';
import { showApiKeyDialogAtom } from './atoms';
import { ApiKeysDialogContent } from './dialog-content';

export const ApiKeysDialog: React.FC = () => {
  const [showDialog, setShowDialog] = useAtom(showApiKeyDialogAtom);
  return (
    <Dialog open={showDialog} onOpenChange={setShowDialog}>
      <DialogContent className="min-w-11/12 md:min-w-2xl max-h-11/12">
        <DialogHeader>
          <DialogTitle>API Keys</DialogTitle>
          <DialogDescription>
            <p>
              Set your own API Keys here.&nbsp;
              <a
                href="https://github.com/BoundaryML/baml/blob/canary/README.v0.md#switch-from-100s-of-models-in-a-couple-lines"
                target="_blank"
                rel="noopener noreferrer"
                className="text-blue-500 hover:underline"
              >
                See BAML v0 providers
              </a>
            </p>
          </DialogDescription>
        </DialogHeader>
        <ApiKeysDialogContent />
      </DialogContent>
    </Dialog>
  );
};
