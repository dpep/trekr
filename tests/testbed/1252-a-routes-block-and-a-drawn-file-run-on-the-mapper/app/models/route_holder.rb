class RouteHolder
  def self.routes
    @routes ||= ActionDispatch::Routing::RouteSet.new
  end

  routes.draw do
    post "ping"
  end
end
