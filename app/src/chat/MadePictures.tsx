import { useContext } from "react";
import { AnswerImage, ChatImagesContext } from "./AnswerImage";
import { picturesLeft } from "./placedPictures";
import type { MadeThingsProps } from "./MadeThings";

/** The pictures a reply made and its text does not show. */
export function MadePictures({ messageId, steps, drawn }: MadeThingsProps) {
  const made = useContext(ChatImagesContext).filter((image) => image.origin === "generated" && image.messageId === messageId);
  const titleOf = (path?: string) => steps.findLast((step) => step.image?.path === path)?.image?.title;
  return picturesLeft(made, drawn).map((image) => <AnswerImage key={image.id} src={image.id} title={titleOf(image.path)} />);
}
