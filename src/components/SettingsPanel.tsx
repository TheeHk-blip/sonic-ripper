import { Settings } from 'lucide-react';
import FormatQualitySection from './settings/FormatQualitySection';
import OrganizationSection from './settings/OrganizationSection';
import SpeedLimitControl from './settings/SpeedLimitControl';
import TraySection from './settings/TraySection';
import CookiesSection from './settings/CookiesSection';
import EngineSection from './settings/EngineSection';

export default function SettingsPanel() {
  return (
    <div className="px-5 py-3 shadow-xl relative">
      <div className="flex items-center gap-3 mb-6">
        <Settings className="size-5 text-cream" />
        <h2 className="uppercase font-display">Export Configuration</h2>
      </div>

      <FormatQualitySection />

      <div className="border-t border-olive pt-6 mt-6">
        <label className="block text-sm uppercase tracking-[0.2em] mb-3 font-semibold">
          Tagging &amp; Organization
        </label>

        <OrganizationSection />

        <div className="space-y-4 mt-4">
          <SpeedLimitControl variant="panel" />
          <TraySection />
        </div>
      </div>

      <CookiesSection />
      <EngineSection />
    </div>
  );
}
