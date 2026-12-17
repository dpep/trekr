class Post
  def title = :post
  def show = title
end
class Plain
  def title = :plain
  def show = title
end
module Billing
  class Invoice
    def title = :invoice
    def show = title
  end
end
