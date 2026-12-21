import { Icon } from "../icons";

export function ImageArrows({ index, total, move, loop = false }: {
  index: number;
  total: number;
  move: (index: number) => void;
  loop?: boolean;
}) {
  if (total < 2) return null;
  return (
    <>
      <button type="button" class="image-arrow prev" aria-label="上一张"
        disabled={!loop && index === 0} onClick={() => move(index - 1)}>
        <Icon name="previous" />
      </button>
      <button type="button" class="image-arrow next" aria-label="下一张"
        disabled={!loop && index === total - 1} onClick={() => move(index + 1)}>
        <Icon name="next" />
      </button>
    </>
  );
}
