import {
  IconAdjustmentsHorizontal,
  IconAppWindow,
  IconBellOff,
  IconBlur,
  IconBrandChrome,
  IconBrandDiscord,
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
    case "shieldLock":
      return <IconShieldLock {...props} />;
    case "refresh":
      return <IconRefresh {...props} />;
    case "chevronDown":
      return <IconChevronDown {...props} />;
    case "adjustments":
      return <IconAdjustmentsHorizontal {...props} />;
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
