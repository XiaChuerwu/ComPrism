import type { LucideProps } from "lucide-react";
import {
  AlertCircle,
  ArrowDown,
  Check,
  ChevronDown,
  Copy,
  FolderOpen,
  Info,
  LayoutGrid,
  Loader2,
  Minus,
  PanelLeft,
  Pause,
  Pencil,
  Play,
  Plus,
  Pyramid,
  RefreshCw,
  Search,
  Server,
  Settings,
  Square,
  Terminal,
  Trash2,
  Usb,
  X,
} from "lucide-react";

const DEFAULT_STROKE = 1.65;

export function PrismLogoIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Pyramid size={size} strokeWidth={strokeWidth} {...props} />;
}

export function SidebarToggleIcon({
  size = 18,
  strokeWidth = DEFAULT_STROKE,
  ...props
}: LucideProps) {
  return <PanelLeft size={size} strokeWidth={strokeWidth} {...props} />;
}

export function DashboardIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <LayoutGrid size={size} strokeWidth={strokeWidth} {...props} />;
}

export function LogsIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Terminal size={size} strokeWidth={strokeWidth} {...props} />;
}

export function AgentIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Server size={size} strokeWidth={strokeWidth} {...props} />;
}

export function SettingsIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Settings size={size} strokeWidth={strokeWidth} {...props} />;
}

export function RefreshIcon({ size = 15, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <RefreshCw size={size} strokeWidth={strokeWidth} {...props} />;
}

export function PlusIcon({ size = 15, strokeWidth = 1.85, ...props }: LucideProps) {
  return <Plus size={size} strokeWidth={strokeWidth} {...props} />;
}

export function MinusIcon({ size = 14, strokeWidth = 1.85, ...props }: LucideProps) {
  return <Minus size={size} strokeWidth={strokeWidth} {...props} />;
}

export function AlertCircleIcon({
  size = 15,
  strokeWidth = DEFAULT_STROKE,
  ...props
}: LucideProps) {
  return <AlertCircle size={size} strokeWidth={strokeWidth} {...props} />;
}

export function InfoIcon({
  size = 15,
  strokeWidth = DEFAULT_STROKE,
  ...props
}: LucideProps) {
  return <Info size={size} strokeWidth={strokeWidth} {...props} />;
}

export function CopyIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Copy size={size} strokeWidth={strokeWidth} {...props} />;
}

export function CheckIcon({ size = 14, strokeWidth = 2, ...props }: LucideProps) {
  return <Check size={size} strokeWidth={strokeWidth} {...props} />;
}

export function PauseIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Pause size={size} strokeWidth={strokeWidth} {...props} />;
}

export function PlayIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Play size={size} strokeWidth={strokeWidth} {...props} />;
}

export function EditIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Pencil size={size} strokeWidth={strokeWidth} {...props} />;
}

export function TrashIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Trash2 size={size} strokeWidth={strokeWidth} {...props} />;
}

export function SearchIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Search size={size} strokeWidth={strokeWidth} {...props} />;
}

export function CloseIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <X size={size} strokeWidth={strokeWidth} {...props} />;
}

export function FolderIcon({ size = 15, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <FolderOpen size={size} strokeWidth={strokeWidth} {...props} />;
}

export function TerminalPathIcon({
  size = 15,
  strokeWidth = DEFAULT_STROKE,
  ...props
}: LucideProps) {
  return <Terminal size={size} strokeWidth={strokeWidth} {...props} />;
}

export function UsbPortIcon({ size = 16, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <Usb size={size} strokeWidth={strokeWidth} {...props} />;
}

export function ArrowDownIcon({ size = 14, strokeWidth = DEFAULT_STROKE, ...props }: LucideProps) {
  return <ArrowDown size={size} strokeWidth={strokeWidth} {...props} />;
}

export function ChevronDownIcon({
  size = 14,
  strokeWidth = DEFAULT_STROKE,
  ...props
}: LucideProps) {
  return <ChevronDown size={size} strokeWidth={strokeWidth} {...props} />;
}

export function SpinnerIcon({ size = 20, strokeWidth = 1.8, ...props }: LucideProps) {
  return <Loader2 size={size} strokeWidth={strokeWidth} {...props} />;
}

export function WinMinimizeIcon() {
  return <Minus size={13} strokeWidth={1.6} />;
}

export function WinMaximizeIcon() {
  return <Square size={11} strokeWidth={1.6} />;
}

export function WinRestoreIcon() {
  return <Copy size={11} strokeWidth={1.6} />;
}

export function WinCloseIcon() {
  return <X size={14} strokeWidth={1.6} />;
}
