import { AnimatePresence, motion } from "framer-motion";
import { Icon } from "./icons/Icon";

/** Says what dropping the dragged files here does. */
export function DropOverlay({ open, label }: { open: boolean; label: string }) {
  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          className="absolute inset-3 z-50 rounded-lg border border-dashed border-rule-strong bg-surface-base/80 flex items-center justify-center pointer-events-none"
        >
          <div className="flex flex-col items-center gap-2 text-text-secondary">
            <Icon name="file-arrow-up" size={24} />
            <p className="text-[0.9375rem] font-medium text-text-primary">{label}</p>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
