import { memo } from 'react';
import { useAppSettings } from '../../context/AppSettingsContext';
import ToggleSwitch from '../ui/ToggleSwitch';

function TraySection() {
  const { appSettings, saveTrayBehavior } = useAppSettings();
  const closeToTray = appSettings?.closeToTray ?? true;
  const minimizeToTray = appSettings?.minimizeToTray ?? false;

  const toggle = async (patch: { closeToTray?: boolean; minimizeToTray?: boolean }) => {
    try {
      await saveTrayBehavior(patch);
    } catch (err) {
      console.error('Failed to save tray behavior:', err);
    }
  };

  return (
    <div className="space-y-4 pt-2 border-t border-olive/30">
      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <span className="text-xs font-black uppercase tracking-wider text-cream">
            Close to System Tray
          </span>
          <span className="text-[10px] md:text-sm text-rust leading-relaxed">
            Clicking the close button hides Sonic Ripper to the tray instead of exiting. Use Quit in
            the tray menu to close completely.
          </span>
        </div>
        <ToggleSwitch
          label="Close to System Tray"
          checked={closeToTray}
          onChange={() => toggle({ closeToTray: !closeToTray })}
        />
      </div>

      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <span className="text-xs font-black uppercase tracking-wider text-cream">
            Minimize to System Tray
          </span>
          <span className="text-[10px] md:text-sm text-rust leading-relaxed">
            Clicking the minimize button hides the window to the tray instead of the taskbar.
          </span>
        </div>
        <ToggleSwitch
          label="Minimize to System Tray"
          checked={minimizeToTray}
          onChange={() => toggle({ minimizeToTray: !minimizeToTray })}
        />
      </div>
    </div>
  );
}

export default memo(TraySection);
