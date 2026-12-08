import React from "react";
import { type } from "@tauri-apps/plugin-os";
import { Slider } from "../ui/Slider";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface MuteWhileRecordingToggleProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const MuteWhileRecording: React.FC<MuteWhileRecordingToggleProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();

    const muteEnabled = getSetting("mute_while_recording") ?? false;

    const speakersOnly = getSetting("mute_only_on_speakers") ?? false;
    const duck = getSetting("duck_headphones_while_recording") ?? false;

    return (
      <>
        <ToggleSwitch
          checked={muteEnabled}
          onChange={(enabled) => updateSetting("mute_while_recording", enabled)}
          isUpdating={isUpdating("mute_while_recording")}
          label={t("settings.debug.muteWhileRecording.label")}
          description={t("settings.debug.muteWhileRecording.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
        />
        {muteEnabled && (
          <ToggleSwitch
            checked={speakersOnly}
            onChange={(enabled) =>
              updateSetting("mute_only_on_speakers", enabled)
            }
            isUpdating={isUpdating("mute_only_on_speakers")}
            label={t("settings.debug.muteOnlyOnSpeakers.label")}
            description={t("settings.debug.muteOnlyOnSpeakers.description")}
            descriptionMode={descriptionMode}
            grouped={grouped}
          />
        )}
        {(type() === "linux" || type() === "macos") && muteEnabled && speakersOnly && (
          <>
            <ToggleSwitch
              checked={duck}
              onChange={(enabled) =>
                updateSetting("duck_headphones_while_recording", enabled)
              }
              isUpdating={isUpdating("duck_headphones_while_recording")}
              label={t("settings.debug.duckHeadphones.label")}
              description={t("settings.debug.duckHeadphones.description")}
              descriptionMode={descriptionMode}
              grouped={grouped}
            />
            {duck && (
              <Slider
                value={Math.min(
                  100,
                  getSetting("headphone_volume_percent") ?? 25,
                )}
                onChange={(value) =>
                  updateSetting("headphone_volume_percent", value)
                }
                min={0}
                max={100}
                step={1}
                label={t("settings.debug.headphoneVolume.label")}
                description={t("settings.debug.headphoneVolume.description")}
                descriptionMode={descriptionMode}
                grouped={grouped}
                formatValue={(value) => `${value}%`}
              />
            )}
          </>
        )}
      </>
    );
  });
