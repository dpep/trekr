class PostsController < ApplicationController
  def show
    redirect_to posts_path
    redirect_to post_url(1)
    redirect_to post_comments_path(1)
    redirect_to old_path
    redirect_to admin_posts_path
    redirect_to billing.invoices_path
    redirect_to home_path
    redirect_to missing_path
    redirect_to @file.post_path
    Rails.application.routes.url_helpers.post_path(1)
  end
end
