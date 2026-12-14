'use client';

import { motion } from 'framer-motion';
import { atom, useAtomValue, useSetAtom } from 'jotai';
import {
  AlertTriangle,
  Check,
  Circle,
  CircleDot,
  Edit2,
  Eye,
  EyeOff,
  PlusCircle,
  Settings2,
  XCircle,
} from 'lucide-react';
import { useState } from 'react';
import { useToast } from '@/components/hooks/use-toast';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import { envVarsAtom, requiredEnvVarsAtom } from '../../atoms';

const renderedEnvVarsAtom = atom((get) => {
  const envVars = get(envVarsAtom);
  const requiredEnvVars = get(requiredEnvVarsAtom);

  const vars = Object.entries(envVars).map(([key, value]) => ({
    key,
    required: requiredEnvVars.includes(key),
    value,
  }));

  const missingVars = requiredEnvVars.filter((envVar) => !(envVar in envVars));

  vars.push(
    ...missingVars.map((envVar) => ({
      key: envVar,
      required: true,
      value: undefined,
    })),
  );

  vars.sort((a, b) => {
    if (a.required !== b.required) {
      return b.required ? 1 : -1; // Required vars first
    }
    return a.key.localeCompare(b.key); // Then alphabetically within each group
  });
  return vars;
});

export default function EnvVars() {
  const envVars = useAtomValue(renderedEnvVarsAtom);
  const setEnvVars = useSetAtom(envVarsAtom);
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const [editValue, setEditValue] = useState('');
  const [newKey, setNewKey] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const { toast } = useToast();

  const handleEdit = (key: string, value: string | undefined) => {
    setEditingKey(key);
    setEditValue(value ?? '');
    setShowPassword(false);
  };

  const handleSave = async (key: string) => {
    try {
      await new Promise((resolve) => setTimeout(resolve, 1000));
      setEnvVars((prev) => ({ ...prev, [key]: editValue }));
      setEditingKey(null);
      toast({
        description: `${key} has been successfully updated.`,
        title: 'Environment variable updated',
      });
    } catch (error) {
      toast({
        description: 'Failed to update environment variable.',
        title: 'Error',
        variant: 'destructive',
      });
    }
  };

  const handleAddNew = () => {
    if (newKey.trim() === '') {
      toast({
        description: 'Variable name cannot be empty.',
        title: 'Error',
        variant: 'destructive',
      });
      return;
    }
    if (envVars.some((v) => v.key === newKey)) {
      toast({
        description: 'Variable already exists.',
        title: 'Error',
        variant: 'destructive',
      });
      return;
    }
    setEnvVars((prev) => ({ ...prev, [newKey]: '' }));
    setNewKey('');
    toast({
      description: `${newKey} has been added to the environment variables.`,
      title: 'New variable added',
    });
  };

  return (
    <>
      <div className="space-y-2 p-2 text-xs">
        <h3 className="flex items-center gap-2 font-medium text-muted-foreground">
          <Settings2 className="h-4 w-4" />
          Environment Variables
        </h3>
        <div className="text-center text-muted-foreground">
          <p>Set your own API Keys here.</p>
          <a
            className="text-blue-500 hover:underline"
            href="https://github.com/BoundaryML/baml/blob/canary/README.v0.md#switch-from-100s-of-models-in-a-couple-lines"
            rel="noopener noreferrer"
            target="_blank"
          >
            See BAML v0 providers
          </a>
        </div>
        <div className="space-y-1">
          {envVars.map(({ key, value, required }, index) => (
            <TooltipProvider delayDuration={300} key={key}>
              <Tooltip>
                <TooltipTrigger asChild>
                  <motion.div
                    animate={{ opacity: 1, y: 0 }}
                    className="group relative flex items-center gap-2 rounded-sm px-1 py-0.5 transition-colors hover:bg-muted/50"
                    initial={{ opacity: 0, y: 5 }}
                    transition={{ delay: index * 0.1 }}
                  >
                    <div className="relative flex w-fit items-center gap-2">
                      <div className="flex items-center gap-2 group-hover:invisible">
                        {required ? (
                          <CircleDot className="h-3 w-3 text-muted-foreground" />
                        ) : (
                          <Circle className="h-3 w-3 text-muted-foreground" />
                        )}
                        {!value || value === '' ? (
                          <AlertTriangle className="h-4 w-4 rounded-full bg-orange-300 p-0.5 text-white" />
                        ) : (
                          <Check className="h-4 w-4 rounded-full bg-green-300 p-0.5 text-white" />
                        )}
                      </div>

                      <div className="absolute left-0 hidden items-center gap-2 group-hover:flex">
                        <Button
                          className="h-4 w-4 p-0"
                          onClick={(e) => {
                            e.preventDefault();
                            setEnvVars((prev) => {
                              const newVars = { ...prev };
                              delete newVars[key];
                              return newVars;
                            });
                          }}
                          size="sm"
                          variant="ghost"
                        >
                          <XCircle className="h-4 w-4 text-muted-foreground hover:text-destructive" />
                        </Button>
                        <Button
                          className="h-4 w-4 p-0"
                          onClick={(e) => {
                            e.preventDefault();
                            handleEdit(key, value);
                          }}
                          size="sm"
                          variant="ghost"
                        >
                          <Edit2 className="h-4 w-4 text-muted-foreground hover:text-primary" />
                        </Button>
                      </div>
                    </div>

                    <code className="font-mono text-xs text-muted-foreground transition-colors group-hover:text-foreground">
                      {key}
                    </code>
                  </motion.div>
                </TooltipTrigger>
                <TooltipContent className="text-xs" side="right">
                  {value !== undefined && value !== ''
                    ? 'Click to edit'
                    : 'Variable needs to be set'}
                </TooltipContent>
              </Tooltip>
            </TooltipProvider>
          ))}
        </div>
        <div className="mt-4 flex items-center space-x-2">
          <Input
            className="h-8 text-xs"
            onChange={(e) => setNewKey(e.target.value)}
            placeholder="Var name"
            value={newKey}
          />
          <Button onClick={handleAddNew} size="sm" variant={'outline'}>
            <PlusCircle className="mr-2 h-4 w-4" />
            Add
          </Button>
        </div>
      </div>

      <Dialog
        onOpenChange={(open) => !open && setEditingKey(null)}
        open={editingKey !== null}
      >
        <DialogContent className="sm:max-w-[425px]">
          <DialogHeader>
            <DialogTitle className="text-sm">
              Edit Environment Variable: {editingKey}
            </DialogTitle>
          </DialogHeader>
          <div className="relative">
            <Input
              className="pr-8"
              onChange={(e) => setEditValue(e.target.value)}
              type={showPassword ? 'text' : 'password'}
              value={editValue}
            />
            <Button
              className="absolute right-0 top-0 h-full px-3"
              onClick={() => setShowPassword(!showPassword)}
              size="sm"
              type="button"
              variant="ghost"
            >
              {showPassword ? (
                <EyeOff className="h-4 w-4" />
              ) : (
                <Eye className="h-4 w-4" />
              )}
            </Button>
          </div>
          <DialogFooter>
            <Button
              onClick={() => setEditingKey(null)}
              type="button"
              variant="ghost"
            >
              Cancel
            </Button>
            <Button
              onClick={() => {
                if (editingKey) {
                  void handleSave(editingKey);
                }
              }}
              type="submit"
            >
              Save
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
