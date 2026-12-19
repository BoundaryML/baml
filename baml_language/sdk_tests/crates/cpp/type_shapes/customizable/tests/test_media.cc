#include <baml_sdk.h>
#include <baml_test.h>

#include <optional>
#include <string>
#include <variant>

namespace {

const std::string kUrl = "https://example.com/asset";

using AllMedia =
    baml::variant<baml::audio, baml::image, baml::pdf, baml::video>;

template <typename Kind>
void expect_all_media_round_trip(const Kind& value) {
  const AllMedia back = baml_sdk::media::round_trip_all_media(AllMedia{value});
  BAML_ASSERT(std::holds_alternative<Kind>(back));
  BAML_ASSERT_EQ(std::get<Kind>(back).url(), std::optional<std::string>(kUrl));
}

}

BAML_TEST(media_round_trip_all_media) {
  expect_all_media_round_trip(
      baml_sdk::media::return_image(kUrl, std::nullopt));
  expect_all_media_round_trip(
      baml_sdk::media::return_audio(kUrl, std::nullopt));
  expect_all_media_round_trip(
      baml_sdk::media::return_video(kUrl, std::nullopt));
  expect_all_media_round_trip(baml_sdk::media::return_pdf(kUrl, std::nullopt));
}

BAML_TEST(media_round_trip_media_or_image_class) {
  using ImageOrClass = baml::variant<baml::image, baml_sdk::media::Image>;

  const ImageOrClass media = baml_sdk::media::round_trip_media_or_image_class(
      ImageOrClass{baml_sdk::media::return_image(kUrl, std::nullopt)});
  BAML_ASSERT(std::holds_alternative<baml::image>(media));
  BAML_ASSERT_EQ(std::get<baml::image>(media).url(),
                 std::optional<std::string>(kUrl));

  const baml_sdk::media::Image labelled{"cover"};
  const ImageOrClass cls =
      baml_sdk::media::round_trip_media_or_image_class(ImageOrClass{labelled});
  BAML_ASSERT(std::holds_alternative<baml_sdk::media::Image>(cls));
  BAML_ASSERT(std::get<baml_sdk::media::Image>(cls) == labelled);
}
