import type { ColorValue } from "react-native";
import Svg, { Path } from "react-native-svg";
import { withUniwind } from "uniwind";

const ThemedPath = withUniwind(Path);

export function T3Wordmark(props: {
  readonly height: number;
  readonly color?: ColorValue;
  readonly colorClassName?: string;
}) {
  const aspectRatio = 96 / 64;
  return (
    <Svg
      accessibilityLabel="Backchat"
      height={props.height}
      width={props.height * aspectRatio}
      viewBox="0 0 96 64"
    >
      <ThemedPath
        d="M8 6H32V16H19V48H32V58H8V6ZM88 6H64V16H77V48H64V58H88V6Z"
        color={props.color}
        colorClassName={props.colorClassName}
        fill="currentColor"
      />
    </Svg>
  );
}
