import type { ColorValue } from "react-native";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);

export function T3Wordmark(props: {
  readonly height: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}) {
  const aspectRatio = 116 / 48;
  return (
    <Svg
      accessibilityLabel="AIO"
      height={props.height}
      width={props.height * aspectRatio}
      viewBox="2 4 116 48"
    >
      <ThemedPath
        d="M19 4 H29 L46 52 H35 L31.5 42 H16.5 L13 52 H2 Z M24 16.5 L19.2 32 H28.8 Z M52 4 H63 V52 H52 Z M94 4 A24 24 0 1 0 94 52 A24 24 0 1 0 94 4 Z M94 14.5 A13.5 13.5 0 1 0 94 41.5 A13.5 13.5 0 1 0 94 14.5 Z"
        fillRule="evenodd"
        clipRule="evenodd"
        color={props.color}
        colorClassName={props.colorClassName}
        fill="currentColor"
      />
    </Svg>
  );
}
