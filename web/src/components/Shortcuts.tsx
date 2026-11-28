import * as Dialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';

const GROUPS: { title: string; keys: [string[], string][] }[] = [
  {
    title: 'Anywhere',
    keys: [
      [['⌘', 'K'], 'Search or jump to'],
      [['g', 'o'], 'Overview'],
      [['g', 'i'], 'Issues'],
      [['g', 'r'], 'Releases'],
      [['g', 'f'], 'Feedback'],
      [['g', 'u'], 'Usage'],
      [['g', 's'], 'Settings'],
      [['?'], 'This list'],
    ],
  },
  {
    title: 'Issue list',
    keys: [
      [['j'], 'Next issue'],
      [['k'], 'Previous issue'],
      [['↵'], 'Open'],
      [['x'], 'Select'],
      [['r'], 'Resolve'],
      [['i'], 'Ignore until it escalates'],
      [['u'], 'Reopen'],
      [['/'], 'Search'],
    ],
  },
  {
    title: 'Issue',
    keys: [
      [['r'], 'Resolve'],
      [['i'], 'Ignore'],
      [['u'], 'Reopen'],
      [['['], 'Older event'],
      [[']'], 'Newer event'],
      [['esc'], 'Back to the list'],
    ],
  },
];

export function Shortcuts({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <AnimatePresence>
        {open && (
          <Dialog.Portal forceMount>
            <Dialog.Overlay asChild forceMount>
              <motion.div className="overlay" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.15 }} />
            </Dialog.Overlay>
            <Dialog.Content asChild forceMount aria-describedby={undefined}>
              <motion.div
                className="dialog shortcuts"
                initial={{ opacity: 0, scale: 0.97, y: 8 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.12 } }}
                transition={{ type: 'spring', stiffness: 500, damping: 36 }}
              >
                <div className="dialog-head">
                  <Dialog.Title>Keyboard shortcuts</Dialog.Title>
                  <Dialog.Close className="btn ghost icon sm" aria-label="Close">
                    <X size={16} />
                  </Dialog.Close>
                </div>
                <div className="sc-grid">
                  {GROUPS.map((g) => (
                    <div key={g.title}>
                      <div className="eyebrow sc-title">{g.title}</div>
                      {g.keys.map(([ks, label]) => (
                        <div key={label} className="sc-row">
                          <span>{label}</span>
                          <span className="sc-keys">
                            {ks.map((k, i) => (
                              <span key={i} className="kbd">
                                {k}
                              </span>
                            ))}
                          </span>
                        </div>
                      ))}
                    </div>
                  ))}
                </div>
              </motion.div>
            </Dialog.Content>
          </Dialog.Portal>
        )}
      </AnimatePresence>
    </Dialog.Root>
  );
}
