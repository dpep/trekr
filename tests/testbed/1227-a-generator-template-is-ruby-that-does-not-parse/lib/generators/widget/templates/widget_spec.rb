require "rails_helper"

RSpec.describe "<%= class_name %>", <%= type_metatag(:model) %> do
  it { Widget.new.track }
end
