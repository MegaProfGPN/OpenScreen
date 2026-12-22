import {
  IconAdjustmentsHorizontal,
  IconAlertTriangle,
  IconAppWindow,
  IconBellOff,
  IconBlur,
  IconBrandChrome,
  IconBrandDiscord,
  IconBrandTelegram,
  IconBrandWhatsapp,
  IconBrandYoutube,
  IconBrandZoom,
  IconBroadcast,
  IconCheck,
  IconChevronDown,
  IconClockShield,
  IconCode,
  IconDeviceDesktop,
  IconDotsVertical,
  IconDualScreen,
  IconExternalLink,
  IconEye,
  IconEyeOff,
  IconKey,
  IconKeyboard,
  IconMaximize,
  IconMinimize,
  IconMinus,
  IconPin,
  IconPinnedOff,
  IconPlugConnected,
  IconRefresh,
  IconShieldLock,
  IconSnowflake,
  IconTrash,
  IconX,
} from "@tabler/icons-react";

interface TablerIconProps {
  name: string;
  size?: number;
  stroke?: number;
  className?: string;
}

export function TablerIcon({
  name,
  size = 16,
  stroke = 1.5,
  className,
}: TablerIconProps) {
  const props = { size, stroke, className };

  switch (name) {
    case "whatsapp":
      return <IconBrandWhatsapp {...props} />;
    case "youtube":
      return <IconBrandYoutube {...props} />;
    case "discord":
      return <IconBrandDiscord {...props} />;
    case "telegram":
      return <IconBrandTelegram {...props} />;
    case "zoom":
      return <IconBrandZoom {...props} />;
    case "chrome":
      return <IconBrandChrome {...props} />;
    case "code":
      return <IconCode {...props} />;
    case "bellOff":
      return <IconBellOff {...props} />;
    case "key":
      return <IconKey {...props} />;
    case "keyboard":
      return <IconKeyboard {...props} />;
    case "snowflake":
      return <IconSnowflake {...props} />;
    case "clockShield":
      return <IconClockShield {...props} />;
    case "blur":
      return <IconBlur {...props} />;
    case "eye":
      return <IconEye {...props} />;
    case "eyeOff":
      return <IconEyeOff {...props} />;
    case "broadcast":
      return <IconBroadcast {...props} />;
    case "desktop":
      return <IconDeviceDesktop {...props} />;
    case "dotsVertical":
      return <IconDotsVertical {...props} />;
    case "dualScreen":
      return <IconDualScreen {...props} />;
    case "externalLink":
      return <IconExternalLink {...props} />;
    case "shieldLock":
      return <IconShieldLock {...props} />;
    case "refresh":
      return <IconRefresh {...props} />;
    case "chevronDown":
      return <IconChevronDown {...props} />;
    case "adjustments":
      return <IconAdjustmentsHorizontal {...props} />;
    case "alert":
      return <IconAlertTriangle {...props} />;
    case "plug":
      return <IconPlugConnected {...props} />;
    case "check":
      return <IconCheck {...props} />;
    case "minus":
      return <IconMinus {...props} />;
    case "expand":
      return <IconMaximize {...props} />;
    case "restore":
      return <IconMinimize {...props} />;
    case "windowMaximize":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth={stroke}
          strokeLinecap="round"
          strokeLinejoin="round"
          className={className}
          aria-hidden="true"
        >
          <rect x="4" y="4" width="16" height="16" rx="3" />
        </svg>
      );
    case "windowRestore":
      return (
        <svg
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth={stroke}
          strokeLinecap="round"
          strokeLinejoin="round"
          className={className}
          aria-hidden="true"
        >
          <rect x="3.5" y="7.5" width="13" height="13" rx="2.8" />
          <path d="M7.5 7.5v-1.2a2.8 2.8 0 0 1 2.8 -2.8h7.4a2.8 2.8 0 0 1 2.8 2.8v7.4a2.8 2.8 0 0 1 -2.8 2.8h-1.2" />
        </svg>
      );
    case "pin":
      return <IconPin {...props} />;
    case "pinOff":
      return <IconPinnedOff {...props} />;
    case "trash":
      return <IconTrash {...props} />;
    case "close":
      return <IconX {...props} />;
    case "appWindow":
    default:
      return <IconAppWindow {...props} />;
  }
}
