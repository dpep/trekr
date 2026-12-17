class OrderTest < ActiveSupport::TestCase
  setup do
    @order = Order.new
  end

  test "total" do
    assert @order.total
  end

  def twice = @order
end
