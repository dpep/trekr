RSpec.describe "one with a label" do
  let(:label) { 1 }

  include_examples "a label"
end

RSpec.describe "one with none" do
  include_examples "a label"
end
