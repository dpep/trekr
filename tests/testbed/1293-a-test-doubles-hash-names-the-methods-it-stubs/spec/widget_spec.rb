RSpec.describe Widget do
  it "weighs" do
    widget = instance_double(Widget, weight: 1)
    allow(Widget.new).to receive_messages(size: 4)
  end
end
